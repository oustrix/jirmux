use crate::config;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const SESSION_NAME_MAX_CHARS: usize = 80;

pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Shell prefix: fail visibly (and wait for Enter) instead of closing the block.
fn guard(cwd: &Path) -> String {
    let dir = shell_quote(&cwd.to_string_lossy());
    format!(
        "command -v claude >/dev/null || {{ echo 'claude not found in PATH'; read; exit 1; }}; \
         cd {dir} || {{ echo 'Cannot cd into '{dir}; read; exit 1; }}; "
    )
}

/// `export NAME='value'; ` for each env var. Invalid or zsh-reserved names
/// (e.g. from a hand-edited config) are skipped, never inserted.
pub(crate) fn exports(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .filter(|(k, _)| config::valid_env_name(k))
        .map(|(k, v)| format!("export {k}={}; ", shell_quote(v)))
        .collect()
}

/// `extra` are further arguments of `claude`.
pub fn resume_command(
    cwd: &Path,
    session_id: &str,
    env: &BTreeMap<String, String>,
    extra: &[String],
) -> String {
    let extra: String = extra
        .iter()
        .map(|a| format!(" {}", shell_quote(a)))
        .collect();
    format!(
        "{}{}exec claude --resume {}{extra}",
        exports(env),
        guard(cwd),
        shell_quote(session_id)
    )
}

pub fn new_command(
    cwd: &Path,
    session_id: &str,
    name: &str,
    env: &BTreeMap<String, String>,
    analysis_note: Option<&str>,
) -> String {
    let note = analysis_note
        .map(|n| format!(" --append-system-prompt {}", shell_quote(n)))
        .unwrap_or_default();
    format!(
        "{}{}exec claude --session-id {} -n {}{}",
        exports(env),
        guard(cwd),
        shell_quote(session_id),
        shell_quote(name),
        note
    )
}

/// The first candidate that exists on disk.
pub fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

/// Candidate locations for the `rex` binary: every directory of PATH first
/// (the app may be started from Finder with a minimal PATH), then well-known
/// install locations.
fn default_rex_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::split_paths(&config::augmented_path())
        .map(|d| d.join("rex"))
        .collect();
    out.push(config::home_dir().join(
        "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex",
    ));
    out
}

/// `v18.2.0` → `[18, 2, 0]`; `None` for anything else.
fn node_version(dir_name: &str) -> Option<Vec<u64>> {
    dir_name
        .strip_prefix('v')?
        .split('.')
        .map(|p| p.parse().ok())
        .collect()
}

/// Candidate locations for `claude`: every directory of PATH, the native
/// installer's places, then nvm's Node versions, newest first. From Finder
/// nvm is not loaded (it lives in `.zshrc`), so its bin dirs are searched here.
fn claude_candidates(path_var: &std::ffi::OsStr, home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::split_paths(path_var)
        .map(|d| d.join("claude"))
        .collect();
    out.push(home.join(".local/bin/claude"));
    out.push(home.join(".claude/local/claude"));
    let mut nvm: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(home.join(".nvm/versions/node"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((node_version(&e.file_name().to_string_lossy())?, e.path())))
        .collect();
    nvm.sort_by(|a, b| b.0.cmp(&a.0));
    out.extend(nvm.into_iter().map(|(_, d)| d.join("bin/claude")));
    out
}

/// Absolute path of the `claude` binary, searched like `rex`: the app may
/// be started from Finder with a minimal PATH.
pub fn find_claude() -> Option<PathBuf> {
    first_existing(&claude_candidates(
        &config::augmented_path(),
        &config::home_dir(),
    ))
}

/// PATH with the directory of `bin` first: `claude` installed through npm
/// needs the `node` beside it.
pub fn path_with(bin: &Path) -> std::ffi::OsString {
    let path = config::augmented_path();
    let dirs = bin.parent().map(Path::to_path_buf).into_iter();
    std::env::join_paths(dirs.chain(std::env::split_paths(&path))).unwrap_or(path)
}

pub fn session_name(key: &str, summary: &str) -> String {
    format!("{key} {summary}")
        .chars()
        .take(SESSION_NAME_MAX_CHARS)
        .collect()
}

#[derive(serde::Deserialize)]
struct RexSessions {
    sessions: Vec<RexSession>,
}

#[derive(serde::Deserialize)]
struct RexSession {
    session_id: String,
    label: Option<String>,
}

/// Id of the first session labeled `label` in `rex ls --json` output.
fn session_id_by_label(json: &str, label: &str) -> Result<Option<String>, String> {
    let list: RexSessions =
        serde_json::from_str(json).map_err(|e| format!("Unexpected `rex ls` output: {e}"))?;
    Ok(list
        .sessions
        .into_iter()
        .find(|s| s.label.as_deref() == Some(label))
        .map(|s| s.session_id))
}

/// A new window in the task's Rex session, or a new session labeled with the
/// task key. The target is always explicit: started from Finder there is no
/// REX_SESSION, and with several sessions Rex refuses to guess.
fn rex_args(task_key: &str, session_id: Option<&str>, shell_cmd: &str) -> Vec<String> {
    let mut args: Vec<&str> = match session_id {
        Some(id) => vec!["run", "-s", id],
        None => vec!["new", task_key],
    };
    args.extend(["--interactive", "--", "zsh", "-lc", shell_cmd]);
    args.into_iter().map(String::from).collect()
}

fn run_rex(rex: &Path, args: &[String]) -> Result<String, String> {
    let output = Command::new(rex)
        .env("PATH", config::augmented_path())
        .env_remove("REX_SESSION")
        .env_remove("REX_BLOCK")
        .args(args)
        .output()
        .map_err(|e| format!("Failed to start rex ({}): {e}", rex.display()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("rex exited with an error: {}", output.status)
        } else {
            stderr
        })
    }
}

/// Runs `shell_cmd` in a login zsh, in a new window of the Rex session
/// labeled `task_key` (created when missing). Does not wait for the command
/// to finish: rex returns once the block is created.
pub fn launch(task_key: &str, shell_cmd: &str) -> Result<(), String> {
    let rex = first_existing(&default_rex_candidates())
        .ok_or_else(|| "rex not found: install Rex or add it to PATH".to_string())?;
    let list = run_rex(&rex, &["ls".into(), "--json".into()])?;
    let session = session_id_by_label(&list, task_key)?;
    run_rex(&rex, &rex_args(task_key, session.as_deref(), shell_cmd)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_with_spaces_and_quotes() {
        assert_eq!(shell_quote("a b'c"), "'a b'\\''c'");
    }

    #[test]
    fn resume_command_shape() {
        assert_eq!(
            resume_command(Path::new("/x y"), "abc", &BTreeMap::new(), &[]),
            "command -v claude >/dev/null || { echo 'claude not found in PATH'; read; exit 1; }; cd '/x y' || { echo 'Cannot cd into ''/x y'; read; exit 1; }; exec claude --resume 'abc'"
        );
    }

    #[test]
    fn new_command_shape() {
        assert_eq!(
            new_command(
                Path::new("/w"),
                "u-1",
                "ALFAIAAS-1 Удаление",
                &BTreeMap::new(),
                None
            ),
            "command -v claude >/dev/null || { echo 'claude not found in PATH'; read; exit 1; }; cd '/w' || { echo 'Cannot cd into ''/w'; read; exit 1; }; exec claude --session-id 'u-1' -n 'ALFAIAAS-1 Удаление'"
        );
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn new_command_exports_env() {
        assert_eq!(
            new_command(
                Path::new("/w"),
                "u-1",
                "n",
                &env(&[("A", "1"), ("B", "x y")]),
                None
            ),
            "export A='1'; export B='x y'; command -v claude >/dev/null || { echo 'claude not found in PATH'; read; exit 1; }; cd '/w' || { echo 'Cannot cd into ''/w'; read; exit 1; }; exec claude --session-id 'u-1' -n 'n'"
        );
    }

    #[test]
    fn new_command_appends_analysis_note_quoted() {
        let cmd = new_command(
            Path::new("/w"),
            "u",
            "n",
            &BTreeMap::new(),
            Some("read /a/K's.md"),
        );
        assert!(
            cmd.ends_with("-n 'n' --append-system-prompt 'read /a/K'\\''s.md'"),
            "{cmd}"
        );
    }

    #[test]
    fn new_command_without_note_unchanged() {
        let cmd = new_command(Path::new("/w"), "u", "n", &BTreeMap::new(), None);
        assert!(
            cmd.ends_with("exec claude --session-id 'u' -n 'n'"),
            "{cmd}"
        );
    }

    #[test]
    fn env_values_are_quoted() {
        let cmd = new_command(
            Path::new("/w"),
            "u",
            "n",
            &env(&[("V", "it's $HOME\n")]),
            None,
        );
        assert!(cmd.contains("export V='it'\\''s $HOME\n'; "), "{cmd}");
    }

    #[test]
    fn invalid_env_names_are_skipped() {
        let cmd = new_command(
            Path::new("/w"),
            "u",
            "n",
            &env(&[("A B", "1"), ("OK", "2"), ("X;rm", "3"), ("status", "4")]),
            None,
        );
        assert!(cmd.starts_with("export OK='2'; command -v claude"), "{cmd}");
    }

    #[test]
    fn resume_command_exports_env() {
        let cmd = resume_command(Path::new("/w"), "abc", &env(&[("A", "1")]), &[]);
        assert!(cmd.starts_with("export A='1'; command -v claude"));
        assert!(cmd.ends_with("exec claude --resume 'abc'"));
    }

    #[test]
    fn resume_command_quotes_extra_args() {
        let extra = [
            "--append-system-prompt".to_string(),
            "K's\nnote".to_string(),
        ];
        let cmd = resume_command(Path::new("/w"), "abc", &BTreeMap::new(), &extra);
        assert!(
            cmd.ends_with("--resume 'abc' '--append-system-prompt' 'K'\\''s\nnote'"),
            "{cmd}"
        );
    }

    #[test]
    fn missing_rex_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(first_existing(&[tmp.path().join("nope")]), None);
    }

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    #[test]
    fn claude_candidates_order_and_nvm_semver() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let nvm = home.join(".nvm/versions/node");
        for v in ["v9.11.2", "v18.2.0", "v18.10.1", "system", "v20.x"] {
            std::fs::create_dir_all(nvm.join(v).join("bin")).unwrap();
        }
        let bin = t.path().join("bin");
        let c = claude_candidates(bin.as_os_str(), &home);
        assert_eq!(
            c,
            [
                bin.join("claude"),
                home.join(".local/bin/claude"),
                home.join(".claude/local/claude"),
                nvm.join("v18.10.1/bin/claude"),
                nvm.join("v18.2.0/bin/claude"),
                nvm.join("v9.11.2/bin/claude"),
            ]
        );
        // Newest Node with claude installed wins over an older one.
        touch(&nvm.join("v9.11.2/bin/claude"));
        touch(&nvm.join("v18.2.0/bin/claude"));
        assert_eq!(first_existing(&c), Some(nvm.join("v18.2.0/bin/claude")));
        touch(&home.join(".claude/local/claude"));
        assert_eq!(first_existing(&c), Some(home.join(".claude/local/claude")));
        touch(&bin.join("claude"));
        assert_eq!(first_existing(&c), Some(bin.join("claude")));
    }

    #[test]
    fn claude_candidates_without_nvm() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        let c = claude_candidates(bin.as_os_str(), t.path());
        assert_eq!(c.len(), 3);
        assert_eq!(first_existing(&c), None);
    }

    #[test]
    fn finds_session_id_by_label() {
        let json = r#"{"sessions":[
            {"session_id":"session:a","label":"other"},
            {"session_id":"session:b","label":"ALFAIAAS-1"},
            {"session_id":"session:c"}
        ]}"#;
        assert_eq!(
            session_id_by_label(json, "ALFAIAAS-1").unwrap(),
            Some("session:b".to_string())
        );
        assert_eq!(session_id_by_label(json, "ALFAIAAS-2").unwrap(), None);
        assert_eq!(
            session_id_by_label(r#"{"sessions":[]}"#, "X").unwrap(),
            None
        );
        assert!(session_id_by_label("not json", "X").is_err());
    }

    #[test]
    fn rex_args_target_existing_session() {
        assert_eq!(
            rex_args("K-1", Some("session:b"), "cmd"),
            [
                "run",
                "-s",
                "session:b",
                "--interactive",
                "--",
                "zsh",
                "-lc",
                "cmd"
            ]
        );
    }

    #[test]
    fn rex_args_create_task_session() {
        assert_eq!(
            rex_args("K-1", None, "cmd"),
            ["new", "K-1", "--interactive", "--", "zsh", "-lc", "cmd"]
        );
    }

    #[test]
    fn session_name_truncates_by_chars() {
        let summary = "Очень длинное описание задачи ".repeat(10);
        let name = session_name("ALFAIAAS-1", &summary);
        assert!(name.chars().count() <= 80);
        assert!(name.starts_with("ALFAIAAS-1"));
    }
}
