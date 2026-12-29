//! One `claude` process of a chat, speaking `stream-json` both ways. The user's
//! chats and the agents that edit run with the user's own settings and may change
//! files; an agent that only reads runs inside the boundary of the analysis, see
//! `chat::agent`.

use super::agent::AgentLaunch;
use super::context::ChatContext;
use super::feed::str_of;
use super::model::ModelChoice;
use crate::analysis::agent::{GIT_ENV, TempFile};
use crate::config;
use crate::launch::script;
use crate::proc::{self, kill_group};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long output may still arrive after the process is gone.
const DRAIN: Duration = Duration::from_millis(500);
/// How long `claude` may take to end by itself.
const TERM_GRACE: Duration = Duration::from_secs(1);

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
    /// What is not chosen is left to the user's settings.
    pub model: ModelChoice,
    /// Allowed in this chat before, as `settings_rules` writes them.
    pub rules: Vec<String>,
    pub context: ChatContext,
    /// What an agent of the pipeline may do; `None` for the user's own chats.
    pub agent: Option<AgentLaunch>,
}

pub fn chat_args(s: &ChatSpec) -> Vec<String> {
    let fixed = s.agent.as_ref().is_some_and(|a| a.read_only);
    let mut args: Vec<String> = [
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
        if fixed { "dontAsk" } else { &s.mode },
    ]
    .map(String::from)
    .to_vec();
    for (flag, value) in [("--model", &s.model.model), ("--effort", &s.model.effort)] {
        if let Some(v) = value {
            args.extend([flag.into(), v.clone()]);
        }
    }
    if fixed {
        // The agent's `--settings` must be the only ones, and nothing allowed in
        // the chat may widen what it may do.
        let context = ChatContext {
            settings: None,
            ..s.context.clone()
        };
        args.extend(context.args(&[]));
    } else {
        args.extend(s.context.args(&s.rules));
    }
    args.extend(s.agent.iter().flat_map(|a| a.args.clone()));
    args.push(if s.resume { "--resume" } else { "--session-id" }.into());
    args.push(s.id.clone());
    args
}

/// Variables of the terminal jirmux may have been started from: with them the
/// chat's hooks would report to that terminal.
fn of_terminal(name: &str) -> bool {
    ["REX_", "AGTERM_", "CLAUDE"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// `claude` through a login zsh, with the user's variables and then `fixed`.
pub(super) fn command(
    bin: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    fixed: &[(&str, &str)],
    cwd: &Path,
) -> Command {
    let mut cmd = Command::new("zsh");
    for (name, _) in std::env::vars_os() {
        if of_terminal(&name.to_string_lossy()) {
            cmd.env_remove(name);
        }
    }
    cmd.arg("-lc")
        .arg(script(bin, args, env, fixed))
        .current_dir(cwd)
        .env("PATH", config::augmented_path());
    cmd
}

pub struct ChatProcess {
    stdin: Arc<Mutex<ChildStdin>>,
    pid: u32,
    exited: Arc<AtomicBool>,
    ending: AtomicBool,
    /// The first `end` has done its work.
    ended: Arc<AtomicBool>,
    /// May hold secrets: removed as soon as the process is gone, though the
    /// chat may keep this struct for longer.
    mcp_file: Arc<Mutex<Option<TempFile>>>,
}

impl ChatProcess {
    /// Starts `claude` through a login zsh, in its own process group.
    /// `on_line` gets every JSON line; `on_exit` comes last, with the last
    /// line of stderr.
    pub fn spawn(
        spec: ChatSpec,
        mut on_line: impl FnMut(Value) + Send + 'static,
        on_exit: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Result<ChatProcess, String> {
        let fixed: &[_] = match &spec.agent {
            Some(a) if a.read_only => &GIT_ENV,
            _ => &[],
        };
        let mut child = command(&spec.bin, &chat_args(&spec), &spec.env, fixed, &spec.cwd)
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
            let _ = err_tx.send(proc::last_line(&buf));
        });
        let exited = Arc::new(AtomicBool::new(false));
        let done = exited.clone();
        let mcp_file = Arc::new(Mutex::new(spec.agent.and_then(|a| a.mcp_file)));
        let file = mcp_file.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            // Before `done`: whoever waits for the end may quit the app next.
            config::lock(&file).take();
            done.store(true, Ordering::SeqCst);
            // What the process left behind may hold the pipes open.
            kill_group(pid as i32);
            let _ = read_rx.recv_timeout(DRAIN);
            on_exit(err_rx.recv_timeout(DRAIN).ok().flatten());
        });
        Ok(ChatProcess {
            stdin: Arc::new(Mutex::new(stdin)),
            pid,
            exited,
            ending: AtomicBool::new(false),
            ended: Arc::default(),
            mcp_file,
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

    /// Ends `claude` and everything it started. It is asked first: then it
    /// ends its commands itself. The rest is killed `TERM_GRACE` later, with
    /// the commands that lead groups of their own. Does not wait; join the
    /// handle for that.
    pub fn end(&self) -> JoinHandle<()> {
        let again = self.ending.swap(true, Ordering::SeqCst);
        let (pid, exited) = (self.pid as i32, self.exited.clone());
        let ended = self.ended.clone();
        let mcp_file = self.mcp_file.clone();
        // Kept open for now: `claude` may exit when it closes, and its commands
        // can be found only while it lives.
        let stdin = self.stdin.clone();
        std::thread::spawn(move || {
            if again {
                // The first call ends it, and then the commands it started.
                let deadline = Instant::now() + TERM_GRACE + Duration::from_secs(3);
                while !ended.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                return;
            }
            if exited.load(Ordering::SeqCst) {
                ended.store(true, Ordering::SeqCst);
                return;
            }
            let groups = proc::descendant_groups(pid).unwrap_or_default();
            drop(stdin);
            // SAFETY: plain signal syscall. The process is a child of ours that
            // was not reaped yet, so the pid is still its own.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            let deadline = Instant::now() + TERM_GRACE;
            while !exited.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !exited.load(Ordering::SeqCst) {
                kill_group(pid);
            }
            // After a kill the thread that waits may not have got to it yet.
            config::lock(&mcp_file).take();
            groups.into_iter().for_each(kill_group);
            ended.store(true, Ordering::SeqCst);
        })
    }
}

impl Drop for ChatProcess {
    fn drop(&mut self) {
        self.end();
    }
}

/// `uuid` becomes the id of the record in the transcript, or its `source_uuid`
/// when Claude reads the message in the middle of a turn.
pub fn user_message(uuid: &str, text: &str) -> Value {
    json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}})
}

fn control(id: &str, request: Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": request})
}

/// Ends the turn. Without `cancel_queued` the messages that wait for it to end
/// would start the next one at once.
pub fn interrupt(id: &str) -> Value {
    control(id, json!({"subtype": "interrupt", "cancel_queued": true}))
}

/// Takes back a message Claude has not read yet.
pub fn cancel_message(uuid: &str) -> Value {
    let request = json!({"subtype": "cancel_async_message", "message_uuid": uuid});
    control(&format!("cancel:{uuid}"), request)
}

pub fn set_mode(id: &str, mode: &str) -> Value {
    control(id, json!({"subtype": "set_permission_mode", "mode": mode}))
}

/// Answered late: until then `get_settings` tells the old model.
pub fn set_model(id: &str, model: &str) -> Value {
    control(id, json!({"subtype": "set_model", "model": model}))
}

pub fn set_effort(id: &str, effort: &str) -> Value {
    let settings = json!({"effortLevel": effort});
    control(
        id,
        json!({"subtype": "apply_flag_settings", "settings": settings}),
    )
}

/// The short answer: the full one makes Claude Code count every part of the
/// context through the API.
pub fn context_usage(id: &str) -> Value {
    control(
        id,
        json!({"subtype": "get_context_usage", "detail": "summary"}),
    )
}

/// A request without arguments, such as `get_settings`.
pub fn ask(id: &str, subtype: &str) -> Value {
    control(id, json!({"subtype": subtype}))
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

/// The rules a permission request suggests for the rest of the chat, given to
/// the running process only (the next one gets `settings_rules`): a
/// suggestion's own destination may be a settings file in the worktree, and the
/// same list may suggest switching the whole chat's mode, which is not applied.
/// Only what `rule_texts` can show is kept.
pub fn chat_rules(suggestions: Option<&Value>) -> Vec<Value> {
    suggestions
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| str_of(s, "type") == Some("addRules") && str_of(s, "behavior") == Some("allow"))
        .filter_map(|s| {
            let mut s = s.clone();
            let rules = s.get_mut("rules")?.as_array_mut()?;
            rules.retain(|r| rule_text(r, as_is).is_some());
            if rules.is_empty() {
                return None;
            }
            s["destination"] = json!("session");
            Some(s)
        })
        .collect()
}

fn as_is(_tool: &str, content: &str) -> String {
    content.to_string()
}

/// `Bash(npm test)`, its content as `write` puts it; `None` for a rule that does
/// not say its tool, or says what it allows in a way that cannot be shown.
fn rule_text(rule: &Value, write: impl Fn(&str, &str) -> String) -> Option<String> {
    let tool = str_of(rule, "toolName")?;
    match rule.get("ruleContent") {
        None | Some(Value::Null) => Some(tool.to_string()),
        Some(content) => Some(format!("{tool}({})", write(tool, content.as_str()?))),
    }
}

/// One per rule of `chat_rules`.
fn each_rule(rules: &[Value], write: impl Fn(&str, &str) -> String) -> Vec<String> {
    rules
        .iter()
        .flat_map(|s| s["rules"].as_array().into_iter().flatten())
        .filter_map(|r| rule_text(r, &write))
        .collect()
}

/// As the user sees them.
pub fn rule_texts(rules: &[Value]) -> Vec<String> {
    each_rule(rules, as_is)
}

/// As Claude Code's settings have them: brackets of a command are told from
/// those of the rule. In a chat the path of `Edit(/src/**)` starts at its folder
/// `cwd`, in settings elsewhere: it is written in full.
pub fn settings_rules(rules: &[Value], cwd: &Path) -> Vec<String> {
    let escape = |content: &str| {
        content
            .replace('\\', r"\\")
            .replace('(', r"\(")
            .replace(')', r"\)")
    };
    each_rule(rules, |tool, content| {
        let has_path = matches!(
            tool,
            "Read" | "Edit" | "Write" | "NotebookEdit" | "Glob" | "Grep"
        );
        let of_chat = has_path && content.starts_with('/') && !content.starts_with("//");
        let from = of_chat.then(|| format!("/{}", cwd.display()));
        escape(&(from.unwrap_or_default() + content))
    })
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
    use super::super::agent::{self, AgentChat};
    use super::*;
    use crate::pipeline::agents::Access;
    use crate::testing::gone;
    use std::sync::mpsc;

    /// An executable `claude` made of a shell script.
    pub(crate) fn fake_claude(dir: &Path, body: &str) -> PathBuf {
        crate::testing::script(&dir.join("claude"), body)
    }

    fn spec(bin: PathBuf, cwd: &Path) -> ChatSpec {
        ChatSpec {
            bin,
            cwd: cwd.to_path_buf(),
            env: BTreeMap::new(),
            id: "id-1".into(),
            resume: false,
            mode: "auto".into(),
            model: ModelChoice::default(),
            rules: Vec::new(),
            context: ChatContext {
                note: "note".into(),
                settings: None,
            },
            agent: None,
        }
    }

    fn read_only() -> AgentLaunch {
        let chat = AgentChat {
            key: "K-1".into(),
            title: "Architect".into(),
            access: Access::Read,
            note: String::new(),
            commands: Vec::new(),
            all_repos: false,
            mcp: Vec::new(),
        };
        agent::launch(&chat, "{}", "atlassian", &[]).unwrap()
    }

    type Lines = mpsc::Receiver<Value>;
    type Exit = mpsc::Receiver<Option<String>>;

    fn start(spec: ChatSpec) -> (ChatProcess, Lines, Exit) {
        let (tx, rx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let p = ChatProcess::spawn(spec, move |v| drop(tx.send(v)), move |e| drop(etx.send(e)))
            .unwrap();
        (p, rx, erx)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn only_a_chosen_model_is_an_argument() {
        let mut s = spec("claude".into(), Path::new("/w"));
        let has = |s: &ChatSpec, f: &str| chat_args(s).iter().any(|a| a == f);
        assert!(!has(&s, "--model") && !has(&s, "--effort"));
        s.model.model = Some("opus".into());
        assert!(chat_args(&s).join(" ").contains("--model opus") && !has(&s, "--effort"));
        s.model.effort = Some("max".into());
        assert!(chat_args(&s).join(" ").contains("--effort max"));
        assert_eq!(
            set_effort("i", "low")["request"],
            json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"low"}})
        );
        assert_eq!(
            set_model("i", "opus")["request"],
            json!({"subtype":"set_model","model":"opus"})
        );
    }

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
        s.context.settings = Some(json!({}));
        let mut want = common.to_vec();
        want.extend(["--settings", "{}", "--resume", "id-1"]);
        assert_eq!(chat_args(&s), want);
    }

    #[test]
    fn an_agents_mode_is_fixed() {
        let mut s = spec("claude".into(), Path::new("/w"));
        s.context.settings = Some(json!({"autoMemoryDirectory": "/m"}));
        s.agent = Some(read_only());
        for (resume, last) in [(false, "--session-id"), (true, "--resume")] {
            s.resume = resume;
            let args = chat_args(&s);
            for (flag, value) in [
                ("--permission-mode", "dontAsk"),
                ("--settings", r#"{"disableAllHooks":true}"#),
                ("--setting-sources", ""),
            ] {
                let at: Vec<_> = args.iter().filter(|a| *a == flag).collect();
                assert_eq!(at.len(), 1, "{flag}");
                let i = args.iter().position(|a| a == flag).unwrap();
                assert_eq!(args[i + 1], value);
            }
            assert_eq!(args.iter().filter(|a| *a == "--mcp-config").count(), 1);
            assert_eq!(args[args.len() - 2..], [last, "id-1"]);
        }
    }

    #[test]
    fn what_was_allowed_in_the_chat_never_widens_an_agent_that_reads() {
        let mut s = spec("claude".into(), Path::new("/"));
        s.rules = vec!["Bash(rm *)".into()];
        assert!(chat_args(&s).join(" ").contains("Bash(rm *)"));
        s.agent = Some(read_only());
        assert!(!chat_args(&s).join(" ").contains("Bash(rm *)"));
    }

    #[test]
    fn an_agent_that_edits_keeps_the_chats_mode_and_settings() {
        let mut s = spec("claude".into(), Path::new("/w"));
        s.context.settings = Some(json!({}));
        s.agent = Some(AgentLaunch {
            args: vec!["--disallowedTools".into(), "Bash(git push*)".into()],
            read_only: false,
            mcp_file: None,
        });
        let args = chat_args(&s).join(" ");
        assert!(args.contains("--permission-mode auto"));
        assert!(
            args.ends_with("--settings {} --disallowedTools Bash(git push*) --session-id id-1")
        );
    }

    #[test]
    fn an_agents_claude_gets_its_arguments_and_git_variables() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(
            d.path(),
            r#"while [ $# -gt 0 ]; do
  case "$1" in
    --setting-sources) sources="[$2]" ;;
    --mcp-config) config=$(cat "$2" | tr -d '"') ;;
  esac
  shift
done
printf '{"sources":"%s","config":"%s","locks":"%s"}\n' "$sources" "$config" "$GIT_OPTIONAL_LOCKS""#,
        );
        let mut s = spec(bin, d.path());
        // The user's own does not win.
        s.env.insert("GIT_OPTIONAL_LOCKS".into(), "1".into());
        s.agent = Some(read_only());
        let (_p, lines, _exit) = start(s);
        assert_eq!(
            lines.recv_timeout(WAIT).unwrap(),
            json!({"sources": "[]", "config": "{mcpServers:{}}", "locks": "0"})
        );
    }

    #[test]
    fn the_mcp_file_lives_as_long_as_the_process() {
        let d = tempfile::tempdir().unwrap();
        let with_file = |body: &str, cwd: &Path| {
            let mut s = spec(fake_claude(d.path(), body), cwd);
            let agent = read_only();
            let file = agent.mcp_file.as_ref().unwrap().path().to_path_buf();
            s.agent = Some(agent);
            (s, file)
        };

        // It ends by itself, while the chat still holds it.
        let (s, file) = with_file("echo '{}'; read -r l", d.path());
        let (p, lines, exit) = start(s);
        lines.recv_timeout(WAIT).unwrap();
        assert!(file.exists());
        p.send(&json!({})).unwrap();
        exit.recv_timeout(WAIT).unwrap();
        assert!(!file.exists());

        // It is dropped, and takes its time to end.
        let (s, file) = with_file(
            "trap '' TERM; echo '{}'; while :; do sleep 0.05; done",
            d.path(),
        );
        let (p, lines, _exit) = start(s);
        lines.recv_timeout(WAIT).unwrap();
        let ending = p.end();
        drop(p);
        std::thread::sleep(TERM_GRACE / 4);
        assert!(file.exists());
        ending.join().unwrap();
        assert!(!file.exists());

        // It never started.
        let (s, file) = with_file("true", &d.path().join("nope"));
        assert!(ChatProcess::spawn(s, |_| (), |_| ()).is_err());
        assert!(!file.exists());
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
        let (p, lines, exit) = start(s);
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
        let (_p, _l, exit) = start(spec(bin, d.path()));
        assert_eq!(
            exit.recv_timeout(WAIT).unwrap().as_deref(),
            Some("two words")
        );
    }

    #[test]
    fn kill_takes_the_whole_group() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(d.path(), r#"sleep 60 & printf '{"child":%s}\n' $!; wait"#);
        let (p, lines, exit) = start(spec(bin, d.path()));
        let child = lines.recv_timeout(WAIT).unwrap()["child"].as_i64().unwrap() as i32;
        p.end().join().unwrap();
        exit.recv_timeout(WAIT).unwrap();
        assert!(gone(child));
        assert!(p.send(&json!({})).is_err());
    }

    #[test]
    fn rules_are_written_for_the_settings() {
        let rules = json!([{"type": "addRules", "rules": [
            {"toolName": "Read"},
            {"toolName": "Bash", "ruleContent": r"echo 'a\b (c)'"},
            {"toolName": "Bash", "ruleContent": "/bin/ls"},
            {"toolName": "Edit", "ruleContent": "/src/**"},
            {"toolName": "Edit", "ruleContent": "//tmp/x/**"},
        ]}]);
        assert_eq!(
            settings_rules(rules.as_array().unwrap(), Path::new("/wt/K-1")),
            [
                "Read",
                r"Bash(echo 'a\\b \(c\)')",
                "Bash(/bin/ls)",
                "Edit(//wt/K-1/src/**)",
                "Edit(//tmp/x/**)"
            ]
        );
        let args = |settings: Option<Value>, rules: &[&str]| {
            let mut s = spec("claude".into(), Path::new("/"));
            s.context.settings = settings;
            s.rules = rules.iter().map(|r| r.to_string()).collect();
            let args = chat_args(&s);
            assert!(args.iter().filter(|a| *a == "--settings").count() <= 1);
            let at = args.iter().position(|a| a == "--settings")?;
            serde_json::from_str::<Value>(&args[at + 1]).ok()
        };
        assert_eq!(args(None, &[]), None);
        assert_eq!(
            args(Some(json!({"autoMemoryDirectory": "/m"})), &["Read"]),
            Some(json!({"autoMemoryDirectory": "/m", "permissions": {"allow": ["Read"]}}))
        );
        assert_eq!(
            args(None, &["Read"]),
            Some(json!({"permissions": {"allow": ["Read"]}}))
        );
    }

    #[test]
    fn only_rules_that_can_be_shown_are_kept() {
        let add = |rules: Value| json!({"type":"addRules","behavior":"allow","rules":rules});
        let kept = chat_rules(Some(&json!([
            add(json!([{"toolName":"Bash","ruleContent":"ls"}, {"ruleContent":"rm"}, {"toolName":"Read"}])),
            add(json!([{"ruleContent":"rm"}])),
            add(json!([{"toolName":"Bash","ruleContent":["rm"]}])),
            add(json!([])),
            {"type":"addRules","behavior":"allow"},
        ])));
        assert_eq!(rule_texts(&kept), ["Bash(ls)", "Read"]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["rules"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn missing_folder_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let bin = fake_claude(d.path(), "true");
        let s = spec(bin, &d.path().join("nope"));
        assert!(ChatProcess::spawn(s, |_| (), |_| ()).is_err());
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
        assert_eq!(
            interrupt("i")["request"],
            json!({"subtype":"interrupt","cancel_queued":true})
        );
        assert_eq!(
            cancel_message("u")["request"],
            json!({"subtype":"cancel_async_message","message_uuid":"u"})
        );
    }

    #[test]
    fn ending_twice_waits_both_times() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_claude(
            dir.path(),
            r#"trap '' TERM; echo '{"type":"ready"}'; read -r l; sleep 30"#,
        );
        let (p, lines, _exit) = start(spec(bin, dir.path()));
        // Only now it ignores SIGTERM.
        lines.recv_timeout(Duration::from_secs(5)).unwrap();
        let first = p.end();
        p.end().join().unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(1);
        while !p.exited.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < end,
                "the second end did not wait"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        first.join().unwrap();
    }

    #[test]
    fn ending_twice_waits_for_commands_in_their_own_groups_too() {
        let dir = tempfile::tempdir().unwrap();
        // `claude` ends at once, its command only when it is killed.
        let bin = fake_claude(
            dir.path(),
            r#"set -m; (trap '' TERM HUP; while :; do sleep 0.05; done) & printf '{"child":%s}\n' $!; read -r l; sleep 30"#,
        );
        for _ in 0..5 {
            let (p, lines, _exit) = start(spec(bin.clone(), dir.path()));
            let child = lines.recv_timeout(WAIT).unwrap()["child"].as_i64().unwrap() as i32;
            p.end();
            p.end().join().unwrap();
            assert!(p.ended.load(Ordering::SeqCst));
            assert!(gone(child));
        }
    }
}
