use crate::config;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const SESSION_NAME_MAX_CHARS: usize = 80;

pub fn shell_quote(s: &str) -> String {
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

/// `export NAME='value' || { ...fail visibly...; }; ` for each env var (some
/// valid names, like `status`, are read-only in zsh). Names that are not valid shell
/// identifiers (e.g. from a hand-edited config) are skipped, never inserted.
fn exports(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .filter(|(k, _)| config::valid_env_name(k))
        .map(|(k, v)| {
            format!(
                "export {k}={} || {{ echo 'Cannot set {k}'; read; exit 1; }}; ",
                shell_quote(v)
            )
        })
        .collect()
}

pub fn resume_command(cwd: &Path, session_id: &str, env: &BTreeMap<String, String>) -> String {
    format!(
        "{}{}exec claude --resume {}",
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
) -> String {
    format!(
        "{}{}exec claude --session-id {} -n {}",
        exports(env),
        guard(cwd),
        shell_quote(session_id),
        shell_quote(name)
    )
}

/// Returns the first candidate that exists on disk.
pub fn find_rex(candidates: &[PathBuf]) -> Option<PathBuf> {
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

pub fn session_name(key: &str, summary: &str) -> String {
    format!("{key} {summary}")
        .chars()
        .take(SESSION_NAME_MAX_CHARS)
        .collect()
}

/// Opens a new Rex tab running `shell_cmd` in a login zsh. Does not wait for
/// the session to finish: `rex run` returns once the block is created.
pub fn launch(shell_cmd: &str) -> Result<(), String> {
    let rex = find_rex(&default_rex_candidates())
        .ok_or_else(|| "rex not found: install Rex or add it to PATH".to_string())?;
    let output = Command::new(&rex)
        .env("PATH", config::augmented_path())
        .args(["run", "--interactive", "--", "zsh", "-lc", shell_cmd])
        .output()
        .map_err(|e| format!("Failed to start rex ({}): {e}", rex.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("rex exited with an error: {}", output.status)
        } else {
            stderr
        })
    }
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
            resume_command(Path::new("/x y"), "abc", &BTreeMap::new()),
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
                &BTreeMap::new()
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
                &env(&[("A", "1"), ("B", "x y")])
            ),
            "export A='1' || { echo 'Cannot set A'; read; exit 1; }; export B='x y' || { echo 'Cannot set B'; read; exit 1; }; command -v claude >/dev/null || { echo 'claude not found in PATH'; read; exit 1; }; cd '/w' || { echo 'Cannot cd into ''/w'; read; exit 1; }; exec claude --session-id 'u-1' -n 'n'"
        );
    }

    #[test]
    fn env_values_are_quoted() {
        let cmd = new_command(Path::new("/w"), "u", "n", &env(&[("V", "it's $HOME\n")]));
        assert!(cmd.contains("export V='it'\\''s $HOME\n' || "), "{cmd}");
    }

    #[test]
    fn invalid_env_names_are_skipped() {
        let cmd = new_command(
            Path::new("/w"),
            "u",
            "n",
            &env(&[("A B", "1"), ("OK", "2"), ("X;rm", "3")]),
        );
        assert!(cmd.contains("export OK='2' || { echo 'Cannot set OK'; read; exit 1; }; "));
        assert!(!cmd.contains("A B") && !cmd.contains("X;rm"));
    }

    #[test]
    fn resume_command_exports_env() {
        let cmd = resume_command(Path::new("/w"), "abc", &env(&[("A", "1")]));
        assert!(cmd.starts_with(
            "export A='1' || { echo 'Cannot set A'; read; exit 1; }; command -v claude"
        ));
        assert!(cmd.ends_with("exec claude --resume 'abc'"));
    }

    #[test]
    fn missing_rex_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(find_rex(&[tmp.path().join("nope")]), None);
    }

    #[test]
    fn session_name_truncates_by_chars() {
        let summary = "Очень длинное описание задачи ".repeat(10);
        let name = session_name("ALFAIAAS-1", &summary);
        assert!(name.chars().count() <= 80);
        assert!(name.starts_with("ALFAIAAS-1"));
    }
}
