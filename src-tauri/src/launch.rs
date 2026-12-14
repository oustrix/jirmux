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
        "command -v claude >/dev/null || {{ echo 'claude не найден в PATH'; read; exit 1; }}; \
         cd {dir} || {{ echo 'Не удалось перейти в '{dir}; read; exit 1; }}; "
    )
}

pub fn resume_command(cwd: &Path, session_id: &str) -> String {
    format!(
        "{}exec claude --resume {}",
        guard(cwd),
        shell_quote(session_id)
    )
}

pub fn new_command(cwd: &Path, session_id: &str, name: &str) -> String {
    format!(
        "{}exec claude --session-id {} -n {}",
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
    let mut out: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("rex")).collect())
        .unwrap_or_default();
    out.push(PathBuf::from("/usr/local/bin/rex"));
    out.push(PathBuf::from("/opt/homebrew/bin/rex"));
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    out.push(home.join(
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
        .ok_or_else(|| "Не найден rex: установите Rex или добавьте его в PATH".to_string())?;
    let output = Command::new(&rex)
        .args(["run", "--interactive", "--", "zsh", "-lc", shell_cmd])
        .output()
        .map_err(|e| format!("Не удалось запустить rex ({}): {e}", rex.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("rex завершился с ошибкой: {}", output.status)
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
            resume_command(Path::new("/x y"), "abc"),
            "command -v claude >/dev/null || { echo 'claude не найден в PATH'; read; exit 1; }; cd '/x y' || { echo 'Не удалось перейти в ''/x y'; read; exit 1; }; exec claude --resume 'abc'"
        );
    }

    #[test]
    fn new_command_shape() {
        assert_eq!(
            new_command(Path::new("/w"), "u-1", "ALFAIAAS-1 Удаление"),
            "command -v claude >/dev/null || { echo 'claude не найден в PATH'; read; exit 1; }; cd '/w' || { echo 'Не удалось перейти в ''/w'; read; exit 1; }; exec claude --session-id 'u-1' -n 'ALFAIAAS-1 Удаление'"
        );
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
