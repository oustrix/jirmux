use crate::config;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `export NAME='value'; ` for each env var. Invalid or zsh-reserved names
/// (e.g. from a hand-edited config) are skipped, never inserted.
pub(crate) fn exports(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .filter(|(k, _)| config::valid_env_name(k))
        .map(|(k, v)| format!("export {k}={}; ", shell_quote(v)))
        .collect()
}

/// The quoted absolute path of `claude` followed by the quoted arguments.
pub fn shell_cmd(bin: &Path, args: &[String]) -> String {
    let mut s = shell_quote(&bin.to_string_lossy());
    for a in args {
        s.push(' ');
        s.push_str(&shell_quote(a));
    }
    s
}

/// The `zsh -lc` script: user env, then `fixed` (after the user's, so it
/// wins), then `claude`'s own directory first in PATH (MCP servers started
/// through `node`/`npx` need nvm's bin dir, which a login shell from Finder
/// does not have), then `exec claude …`.
pub fn script(
    bin: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    fixed: &[(&str, &str)],
) -> String {
    let dir = bin.parent().unwrap_or(Path::new("/"));
    script_in(&[dir], bin, args, env, fixed)
}

/// `script` with these folders first in PATH.
pub fn script_in(
    dirs: &[&Path],
    bin: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    fixed: &[(&str, &str)],
) -> String {
    let dirs: Vec<_> = dirs
        .iter()
        .map(|d| shell_quote(d.to_string_lossy().trim_end_matches('/')))
        .collect();
    let fixed: String = fixed
        .iter()
        .map(|(k, v)| format!("export {k}={v}; "))
        .collect();
    format!(
        "{}{fixed}export PATH={}:\"$PATH\"; exec {}",
        exports(env),
        dirs.join(":"),
        shell_cmd(bin, args),
    )
}

/// In PATH, or where installers put it that a start from Finder does not know.
pub fn find_program(name: &str, path_var: &std::ffi::OsStr, home: &Path) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .chain(std::iter::once(home.join(".local/bin")))
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The first candidate that exists on disk.
pub fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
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

/// Absolute path of the `claude` binary: the app may be started from Finder
/// with a minimal PATH.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_with_spaces_and_quotes() {
        assert_eq!(shell_quote("a b'c"), "'a b'\\''c'");
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn env_values_are_quoted_and_invalid_names_skipped() {
        let all = [
            ("A B", "1"),
            ("OK", "it's $HOME\n"),
            ("X;rm", "3"),
            ("status", "4"),
        ];
        assert_eq!(exports(&env(&all)), "export OK='it'\\''s $HOME\n'; ");
        assert_eq!(exports(&env(&[])), "");
    }

    #[test]
    fn arguments_are_quoted() {
        assert_eq!(
            shell_cmd(Path::new("/a b/claude"), &["-p".into(), "K's\nnote".into()]),
            "'/a b/claude' '-p' 'K'\\''s\nnote'"
        );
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
}
