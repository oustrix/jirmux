//! One `claude` process of a chat, speaking `stream-json` both ways. Unlike
//! the analysis it runs with the user's own settings and may change files.

use crate::analysis::agent::{kill_group, script};
use crate::{code_index, config};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// How long output may still arrive after the process is gone.
const DRAIN: Duration = Duration::from_millis(500);

pub struct ChatSpec {
    /// Absolute path of `claude`.
    pub bin: PathBuf,
    pub cwd: PathBuf,
    /// The user's variables, exported before `claude` starts.
    pub env: BTreeMap<String, String>,
    pub id: String,
    /// The chat has a transcript already.
    pub resume: bool,
    pub mode: String,
    /// See `context::context_note`.
    pub note: String,
    /// See `context::memory_settings`.
    pub settings: Option<String>,
}

pub fn chat_args(s: &ChatSpec) -> Vec<String> {
    let mut args: Vec<&str> = vec![
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        &s.mode,
        // Without it a resumed chat keeps the note it was started with.
        "--system-prompt-snapshot",
        "off",
        "--append-system-prompt",
        &s.note,
    ];
    if let Some(settings) = &s.settings {
        args.extend(["--settings", settings]);
    }
    args.extend([if s.resume { "--resume" } else { "--session-id" }, &s.id]);
    args.into_iter().map(String::from).collect()
}

/// Variables of the terminal jirmux may have been started from: with them the
/// chat's hooks would report to that terminal.
fn of_terminal(name: &str) -> bool {
    ["REX_", "AGTERM_", "CLAUDE"]
        .iter()
        .any(|p| name.starts_with(p))
}

pub struct ChatProcess {
    stdin: Mutex<ChildStdin>,
    pid: u32,
    exited: Arc<AtomicBool>,
}

impl ChatProcess {
    /// Starts `claude` through a login zsh, in its own process group.
    /// `on_line` gets every JSON line; `on_exit` comes last, with the last
    /// line of stderr.
    pub fn spawn(
        spec: &ChatSpec,
        mut on_line: impl FnMut(Value) + Send + 'static,
        on_exit: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Result<ChatProcess, String> {
        let mut cmd = Command::new("zsh");
        for (name, _) in std::env::vars_os() {
            if of_terminal(&name.to_string_lossy()) {
                cmd.env_remove(name);
            }
        }
        let mut child = cmd
            .arg("-lc")
            .arg(script(&spec.bin, &chat_args(spec), &spec.env, &[]))
            .current_dir(&spec.cwd)
            .env("PATH", config::augmented_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("Could not start claude in {}: {e}", spec.cwd.display()))?;
        let pid = child.id();
        let stdin = child.stdin.take().ok_or("No stdin")?;
        let stdout = child.stdout.take().ok_or("No stdout")?;
        let stderr = child.stderr.take().ok_or("No stderr")?;

        let (read_tx, read_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n') {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_slice(&line) {
                    on_line(v);
                }
            }
            let _ = read_tx.send(());
        });
        let (err_tx, err_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = BufReader::new(stderr).read_to_end(&mut buf);
            let _ = err_tx.send(code_index::last_line(&buf));
        });
        let exited = Arc::new(AtomicBool::new(false));
        let done = exited.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            done.store(true, Ordering::SeqCst);
            // What the process left behind may hold the pipes open.
            kill_group(pid as i32);
            let _ = read_rx.recv_timeout(DRAIN);
            on_exit(err_rx.recv_timeout(DRAIN).ok().flatten());
        });
        Ok(ChatProcess {
            stdin: Mutex::new(stdin),
            pid,
            exited,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn send(&self, v: &Value) -> Result<(), String> {
        let mut stdin = config::lock(&self.stdin);
        writeln!(stdin, "{v}")
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("claude does not take messages: {e}"))
    }

    pub fn kill(&self) {
        if !self.exited.load(Ordering::SeqCst) {
            kill_group(self.pid as i32);
        }
    }
}

impl Drop for ChatProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

/// `uuid` becomes the id of the record in the transcript.
pub fn user_message(uuid: &str, text: &str) -> Value {
    json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}})
}

fn control(id: &str, request: Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": request})
}

pub fn interrupt(id: &str) -> Value {
    control(id, json!({"subtype": "interrupt"}))
}

pub fn set_mode(id: &str, mode: &str) -> Value {
    control(id, json!({"subtype": "set_permission_mode", "mode": mode}))
}

fn answer(request_id: &str, response: Value) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": request_id, "response": response}})
}

pub fn allow(request_id: &str, input: &Value, permissions: Option<Value>) -> Value {
    let mut response = json!({"behavior": "allow", "updatedInput": input});
    if let Some(p) = permissions {
        response["updatedPermissions"] = p;
    }
    answer(request_id, response)
}

/// The answer to a request of a kind jirmux does not know.
pub fn refuse(request_id: &str) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "error", "request_id": request_id, "error": "Not supported"}})
}

/// `interrupt` ends the turn as well.
pub fn deny(request_id: &str, message: &str, interrupt: bool) -> Value {
    let response = json!({"behavior": "deny", "message": message, "interrupt": interrupt});
    answer(request_id, response)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::mpsc;

    /// An executable `claude` made of a shell script.
    pub(crate) fn fake_claude(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("claude");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn spec(bin: PathBuf, cwd: &Path) -> ChatSpec {
        ChatSpec {
            bin,
            cwd: cwd.to_path_buf(),
            env: BTreeMap::new(),
            id: "id-1".into(),
            resume: false,
            mode: "auto".into(),
            note: "note".into(),
            settings: None,
        }
    }

    type Lines = mpsc::Receiver<Value>;
    type Exit = mpsc::Receiver<Option<String>>;

    fn start(spec: &ChatSpec) -> (ChatProcess, Lines, Exit) {
        let (tx, rx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let p = ChatProcess::spawn(spec, move |v| drop(tx.send(v)), move |e| drop(etx.send(e)))
            .unwrap();
        (p, rx, erx)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn args_are_exact() {
        let mut s = spec("claude".into(), Path::new("/w"));
        let common = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            "auto",
            "--system-prompt-snapshot",
            "off",
            "--append-system-prompt",
            "note",
        ];
        let mut want = common.to_vec();
        want.extend(["--session-id", "id-1"]);
        assert_eq!(chat_args(&s), want);
        s.resume = true;
        s.settings = Some("{}".into());
        let mut want = common.to_vec();
        want.extend(["--settings", "{}", "--resume", "id-1"]);
        assert_eq!(chat_args(&s), want);
    }

    #[test]
    fn terminal_variables_are_dropped() {
        for v in [
            "REX_BLOCK",
            "AGTERM_X",
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
        ] {
            assert!(of_terminal(v), "{v}");
        }
        for v in ["PATH", "ANTHROPIC_API_KEY", "MY_CLAUDE"] {
            assert!(!of_terminal(v), "{v}");
        }
    }

    #[test]
    fn exchanges_lines_keeps_user_env_and_skips_garbage() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(
            d.path(),
            r#"echo "not json"
printf '{"cwd":"%s","v":"%s"}\n' "$(pwd -P)" "$CLAUDE_MINE"
read -r line; printf '{"got":%s}\n' "$line""#,
        );
        let mut s = spec(bin, d.path());
        s.env.insert("CLAUDE_MINE".into(), "yes".into());
        let (p, lines, exit) = start(&s);
        let first = lines.recv_timeout(WAIT).unwrap();
        assert_eq!(first["v"], "yes");
        assert_eq!(
            first["cwd"],
            d.path().canonicalize().unwrap().to_string_lossy().as_ref()
        );
        p.send(&user_message("u1", "hi\nthere")).unwrap();
        let got = lines.recv_timeout(WAIT).unwrap();
        assert_eq!(got["got"]["message"]["content"], "hi\nthere");
        assert_eq!(got["got"]["uuid"], "u1");
        assert_eq!(exit.recv_timeout(WAIT).unwrap(), None);
    }

    #[test]
    fn reports_last_stderr_line_on_exit() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(d.path(), "echo one >&2; echo 'two words' >&2; exit 3");
        let (_p, _l, exit) = start(&spec(bin, d.path()));
        assert_eq!(
            exit.recv_timeout(WAIT).unwrap().as_deref(),
            Some("two words")
        );
    }

    #[test]
    fn kill_takes_the_whole_group() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(d.path(), r#"sleep 60 & printf '{"child":%s}\n' $!; wait"#);
        let (p, lines, exit) = start(&spec(bin, d.path()));
        let child = lines.recv_timeout(WAIT).unwrap()["child"].as_i64().unwrap() as i32;
        p.kill();
        exit.recv_timeout(WAIT).unwrap();
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            // SAFETY: signal 0 only asks whether the process exists.
            unsafe { libc::kill(child, 0) != 0 }
        });
        assert!(gone);
        assert!(p.send(&json!({})).is_err());
    }

    #[test]
    fn missing_folder_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(d.path(), "true");
        let s = spec(bin, &d.path().join("nope"));
        assert!(ChatProcess::spawn(&s, |_| (), |_| ()).is_err());
    }

    #[test]
    fn answers_have_the_protocol_shape() {
        let a = allow("r", &json!({"x":1}), Some(json!([{"type":"setMode"}])));
        assert_eq!(
            a,
            json!({"type":"control_response","response":{"subtype":"success","request_id":"r",
                "response":{"behavior":"allow","updatedInput":{"x":1},
                    "updatedPermissions":[{"type":"setMode"}]}}})
        );
        assert_eq!(
            allow("r", &json!({}), None)["response"]["response"],
            json!({"behavior":"allow","updatedInput":{}})
        );
        assert_eq!(
            deny("r", "no", true)["response"]["response"],
            json!({"behavior":"deny","message":"no","interrupt":true})
        );
        assert_eq!(
            set_mode("i", "plan"),
            json!({"type":"control_request","request_id":"i",
                "request":{"subtype":"set_permission_mode","mode":"plan"}})
        );
        assert_eq!(interrupt("i")["request"], json!({"subtype":"interrupt"}));
    }
}
