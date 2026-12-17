//! codebase-memory-mcp: is it installed, wired into Claude Code, and has it
//! indexed the repositories of the root? Claude Code's own files are only
//! read; the tool's CLI is called only for `--version`, `daemon status`,
//! `cli list_projects` and `cli index_repository`.

use crate::config;
use crate::worktree::{Repo, canon};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use ts_rs::TS;

pub const BIN: &str = "codebase-memory-mcp";

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct BinaryInfo {
    pub path: String,
    pub version: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct RepoIndex {
    pub name: String,
    pub path: String,
    pub indexed: bool,
    pub indexed_branch: Option<String>,
    pub default_branch: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct CodeIndexStatus {
    /// `None`: not installed; then every check is false and `repos` lists the
    /// root's repositories, none of them indexed.
    pub binary: Option<BinaryInfo>,
    pub mcp: bool,
    pub skill: bool,
    pub agents: bool,
    pub hooks: bool,
    pub daemon: bool,
    pub repos: Vec<RepoIndex>,
    /// The index could not be read; every repo is then `indexed: false`.
    pub projects_error: Option<String>,
    /// A `code_index_repos` pass is running (filled in by the command).
    pub indexing: bool,
}

/// One project of the code index.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexedProject {
    /// The name graph tools take as their `project` argument.
    pub name: String,
    pub root_path: PathBuf,
    pub branch: Option<String>,
}

pub fn find_binary(path_var: &OsStr, home: &Path) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .map(|d| d.join(BIN))
        .chain(std::iter::once(home.join(".local/bin").join(BIN)))
        .find(|p| is_executable(p))
}

/// `find_binary` with the app's PATH and home.
pub fn find_binary_default() -> Option<PathBuf> {
    find_binary(&config::augmented_path(), &config::home_dir())
}

/// Contents of `~/.claude.json`, empty when absent.
pub fn read_claude_json(home: &Path) -> String {
    std::fs::read_to_string(home.join(".claude.json")).unwrap_or_default()
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn json(s: &str) -> Option<Value> {
    serde_json::from_str(s).ok()
}

fn mcp_registered(claude_json: &str) -> bool {
    json(claude_json)
        .and_then(|v| v.get("mcpServers")?.get(BIN).cloned())
        .is_some()
}

/// The hook events that matter for an agent run: tool calls (graph hints
/// before Grep/Glob/Bash) and session start.
const HOOK_EVENTS: [&str; 2] = ["PreToolUse", "SessionStart"];

fn hooks_installed(settings_json: &str) -> bool {
    let Some(v) = json(settings_json) else {
        return false;
    };
    HOOK_EVENTS.iter().all(|event| {
        v.get("hooks")
            .and_then(|h| h.get(event))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|group| group.get("hooks")?.as_array())
            .flatten()
            .any(is_augment_hook)
    })
}

fn is_augment_hook(hook: &Value) -> bool {
    let command = hook.get("command").and_then(Value::as_str).unwrap_or("");
    let in_args = hook
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("hook-augment")));
    command.contains(BIN) && (in_args || command.contains("hook-augment"))
}

fn skill_installed(claude_dir: &Path) -> bool {
    claude_dir.join("skills/codebase-memory/SKILL.md").is_file()
}

const AGENTS: [&str; 3] = [
    "codebase-memory.md",
    "codebase-memory-scout.md",
    "codebase-memory-auditor.md",
];

fn agents_installed(claude_dir: &Path) -> bool {
    AGENTS
        .iter()
        .all(|a| claude_dir.join("agents").join(a).is_file())
}

/// One page of `cli list_projects --format json`: the projects and, when
/// there are more, the offset of the next page.
fn parse_projects_page(json: &str) -> Result<(Vec<IndexedProject>, Option<u64>), String> {
    let v: Value =
        serde_json::from_str(json).map_err(|e| format!("Unexpected index listing: {e}"))?;
    let list = v
        .get("projects")
        .and_then(Value::as_array)
        .ok_or("Unexpected index listing: no projects")?;
    let projects = list
        .iter()
        .filter_map(|p| {
            Some(IndexedProject {
                name: p.get("name")?.as_str()?.to_string(),
                root_path: PathBuf::from(p.get("root_path")?.as_str()?),
                branch: p.get("branch").and_then(Value::as_str).map(String::from),
            })
        })
        .collect();
    let next = match v.get("has_more").and_then(Value::as_bool) {
        Some(true) => v.get("next_offset").and_then(Value::as_u64),
        _ => None,
    };
    Ok((projects, next))
}

fn match_repos(
    repos: &[Repo],
    projects: &[IndexedProject],
    default_branch: impl Fn(&Path) -> Option<String> + Sync,
) -> Vec<RepoIndex> {
    let by_path: HashMap<PathBuf, &IndexedProject> =
        projects.iter().map(|p| (canon(&p.root_path), p)).collect();
    // `default_branch` spawns git; one thread per repo keeps a big root quick.
    std::thread::scope(|scope| {
        let handles: Vec<_> = repos
            .iter()
            .map(|r| {
                let project = by_path.get(&canon(&r.path)).copied();
                let default_branch = &default_branch;
                scope.spawn(move || RepoIndex {
                    name: r.name.clone(),
                    path: r.path.to_string_lossy().into_owned(),
                    indexed: project.is_some(),
                    indexed_branch: project.and_then(|p| p.branch.clone()),
                    default_branch: project.and_then(|_| default_branch(&r.path)),
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

/// `indexing` is left false: only the command knows whether a pass runs.
pub fn status(home: &Path, path_var: &OsStr, repos: &[Repo]) -> CodeIndexStatus {
    let unindexed = || match_repos(repos, &[], |_| None);
    let Some(bin) = find_binary(path_var, home) else {
        return CodeIndexStatus {
            repos: unindexed(),
            ..Default::default()
        };
    };
    // The three calls are independent; `daemon status` alone takes seconds
    // when the daemon is down, so they run side by side.
    let (version, daemon, projects) = std::thread::scope(|scope| {
        let version = scope.spawn(|| {
            let out = run(&bin, &["--version"], Some(QUICK)).ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines()
                .next()?
                .split_whitespace()
                .last()
                .map(String::from)
        });
        let daemon = scope.spawn(|| {
            run(&bin, &["daemon", "status"], Some(QUICK)).is_ok_and(|o| o.status.success())
        });
        let projects = indexed_projects(&bin);
        (
            version.join().unwrap().unwrap_or_default(),
            daemon.join().unwrap(),
            projects,
        )
    });
    let (repos, projects_error) = match projects {
        Ok(projects) => (
            match_repos(repos, &projects, crate::worktree::default_branch),
            None,
        ),
        Err(e) => (unindexed(), Some(e)),
    };
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let claude_dir = home.join(".claude");
    CodeIndexStatus {
        binary: Some(BinaryInfo {
            path: bin.to_string_lossy().into_owned(),
            version,
        }),
        mcp: mcp_registered(&read_claude_json(home)),
        skill: skill_installed(&claude_dir),
        agents: agents_installed(&claude_dir),
        hooks: hooks_installed(&read(claude_dir.join("settings.json"))),
        daemon,
        repos,
        projects_error,
        indexing: false,
    }
}

const QUICK: Duration = Duration::from_secs(10);
const PAGE: u64 = 500;

/// Every project of the index, all pages.
pub fn indexed_projects(bin: &Path) -> Result<Vec<IndexedProject>, String> {
    let mut all = Vec::new();
    let mut offset = 0;
    loop {
        let (limit, off) = (PAGE.to_string(), offset.to_string());
        let args = [
            "cli",
            "--quiet",
            "list_projects",
            "--format",
            "json",
            "--limit",
            &limit,
            "--offset",
            &off,
        ];
        let out = run(bin, &args, Some(QUICK))?;
        if !out.status.success() {
            return Err(failure(&out, "Could not list indexed projects"));
        }
        let (page, next) = parse_projects_page(&String::from_utf8_lossy(&out.stdout))?;
        all.extend(page);
        match next {
            Some(n) if n > offset => offset = n,
            _ => return Ok(all),
        }
    }
}

pub fn index_repo(bin: &Path, repo: &Path) -> Result<(), String> {
    let path = repo.to_string_lossy();
    let out = run(
        bin,
        &["cli", "--quiet", "index_repository", "--repo-path", &path],
        None,
    )?;
    if out.status.success() {
        Ok(())
    } else {
        Err(failure(&out, "Indexing failed"))
    }
}

/// The last non-empty line of stderr, or `fallback`.
fn failure(out: &Output, fallback: &str) -> String {
    last_line(&out.stderr).unwrap_or_else(|| fallback.to_string())
}

/// The last non-empty line of a process's output, trimmed.
pub(crate) fn last_line(output: &[u8]) -> Option<String> {
    String::from_utf8_lossy(output)
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(String::from)
}

/// Runs the tool with update checks off and the augmented PATH; kills it
/// after `timeout`. Output is read on threads so a full pipe never stalls it.
fn run(bin: &Path, args: &[&str], timeout: Option<Duration>) -> Result<Output, String> {
    let mut child = Command::new(bin)
        .args(args)
        .env("CBM_DISABLE_UPDATE_CHECK", "1")
        .env("PATH", config::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run {BIN}: {e}"))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = match timeout {
        None => child.wait().map_err(|e| e.to_string())?,
        Some(t) => {
            let deadline = Instant::now() + t;
            loop {
                match child.try_wait().map_err(|e| e.to_string())? {
                    Some(s) => break s,
                    None if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("{BIN} did not answer in time"));
                    }
                    None => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn drain<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    })
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    const USER_SETTINGS: &str = r#"{
      "hooks": {
        "PostToolUse": [
          {"hooks": [{"type": "command", "command": "/x/agterm-status.sh active"}]},
          {"matcher": "Read|mcp__.*codebase-memory-mcp__.*",
           "hooks": [{"type": "command", "command": "/Users/a/.local/bin/codebase-memory-mcp", "args": ["hook-augment"], "timeout": 5}]}
        ],
        "SessionStart": [
          {"hooks": [{"type": "command", "command": "rex session-start"}]},
          {"matcher": "startup",
           "hooks": [{"type": "command", "command": "/Users/a/.local/bin/codebase-memory-mcp", "args": ["hook-augment"], "timeout": 5}]}
        ],
        "PreToolUse": [
          {"matcher": "Grep|Glob|Bash",
           "hooks": [{"type": "command", "command": "/Users/a/.local/bin/codebase-memory-mcp", "args": ["hook-augment"], "timeout": 5}]}
        ]
      }
    }"#;

    #[test]
    fn mcp_registered_detects_server() {
        assert!(mcp_registered(
            r#"{"mcpServers":{"codebase-memory-mcp":{"command":"x"}}}"#
        ));
        assert!(!mcp_registered(r#"{"mcpServers":{"other":{}}}"#));
    }

    #[test]
    fn mcp_registered_false_on_missing_or_bad() {
        for s in ["", "{", "{}", "[]"] {
            assert!(!mcp_registered(s), "{s}");
        }
    }

    #[test]
    fn hooks_need_pretooluse_and_sessionstart() {
        assert!(hooks_installed(USER_SETTINGS));
        let mut v: serde_json::Value = serde_json::from_str(USER_SETTINGS).unwrap();
        v["hooks"].as_object_mut().unwrap().remove("SessionStart");
        assert!(!hooks_installed(&v.to_string()));
    }

    #[test]
    fn hooks_accept_hook_augment_in_command() {
        let s = r#"{"hooks":{
          "PreToolUse":[{"hooks":[{"type":"command","command":"/x/codebase-memory-mcp hook-augment"}]}],
          "SessionStart":[{"hooks":[{"type":"command","command":"/x/codebase-memory-mcp hook-augment"}]}]}}"#;
        assert!(hooks_installed(s));
    }

    #[test]
    fn hooks_ignore_other_commands_of_the_tool() {
        let s = r#"{"hooks":{
          "PreToolUse":[{"hooks":[{"type":"command","command":"/x/codebase-memory-mcp","args":["other"]}]}],
          "SessionStart":[{"hooks":[{"type":"command","command":"/x/codebase-memory-mcp hook-augment"}]}]}}"#;
        assert!(!hooks_installed(s));
    }

    #[test]
    fn hooks_false_on_bad_json() {
        assert!(!hooks_installed("nope"));
        assert!(!hooks_installed("{}"));
    }

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    }

    #[test]
    fn skill_and_agents_by_files() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(!skill_installed(d));
        assert!(!agents_installed(d));
        touch(&d.join("skills/codebase-memory/SKILL.md"));
        assert!(skill_installed(d));
        touch(&d.join("agents/codebase-memory.md"));
        touch(&d.join("agents/codebase-memory-scout.md"));
        assert!(!agents_installed(d));
        touch(&d.join("agents/codebase-memory-auditor.md"));
        assert!(agents_installed(d));
    }

    #[test]
    fn parse_projects_page_reads_paths_and_next() {
        let (ps, next) = parse_projects_page(
            r#"{"projects":[{"name":"n","root_path":"/r/a","branch":"master"},
                            {"name":"m","root_path":"/r/b"}],
                "has_more":true,"next_offset":2}"#,
        )
        .unwrap();
        assert_eq!(
            ps,
            vec![
                IndexedProject {
                    name: "n".into(),
                    root_path: "/r/a".into(),
                    branch: Some("master".into())
                },
                IndexedProject {
                    name: "m".into(),
                    root_path: "/r/b".into(),
                    branch: None
                },
            ]
        );
        assert_eq!(next, Some(2));
        let (_, next) = parse_projects_page(r#"{"projects":[],"has_more":false}"#).unwrap();
        assert_eq!(next, None);
    }

    #[test]
    fn parse_projects_page_rejects_non_json() {
        assert!(parse_projects_page("projects: 28").is_err());
        assert!(parse_projects_page(r#"{"nope":1}"#).is_err());
    }

    fn repo(path: &Path) -> Repo {
        Repo {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_path_buf(),
        }
    }

    #[test]
    fn match_repos_by_canonical_path() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        fs::create_dir_all(real.join("a")).unwrap();
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // The index stores the canonical path, the root is given via the link.
        let projects = vec![IndexedProject {
            name: "a".into(),
            root_path: real.join("a").canonicalize().unwrap(),
            branch: Some("feature/X".into()),
        }];
        let got = match_repos(&[repo(&link.join("a"))], &projects, |_| {
            Some("master".into())
        });
        assert_eq!(got.len(), 1);
        assert!(got[0].indexed);
        assert_eq!(got[0].name, "a");
        assert_eq!(got[0].indexed_branch.as_deref(), Some("feature/X"));
        assert_eq!(got[0].default_branch.as_deref(), Some("master"));
    }

    #[test]
    fn unmatched_repo_is_not_indexed() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("b")).unwrap();
        let got = match_repos(&[repo(&t.path().join("b"))], &[], |_| {
            panic!("default branch asked for an unindexed repo")
        });
        assert!(!got[0].indexed);
        assert_eq!(got[0].indexed_branch, None);
        assert_eq!(got[0].default_branch, None);
    }

    /// A fake `codebase-memory-mcp` at `home/.local/bin`: `--version` prints
    /// 0.13.0, `daemon status` exits 1, `list_projects` prints
    /// `home/projects.out`, `index_repository` appends the repo to
    /// `home/indexed.log` and fails for a repo named `bad`.
    pub(crate) fn fake_binary(home: &Path) -> PathBuf {
        let bin = home.join(".local/bin").join(BIN);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let script = format!(
            r#"#!/bin/sh
H='{home}'
case "$1" in
  --version) echo "codebase-memory-mcp 0.13.0"; exit 0;;
  daemon) echo "daemon: not running"; exit 1;;
esac
[ "$CBM_DISABLE_UPDATE_CHECK" = "1" ] || {{ echo "update check on" >&2; exit 9; }}
shift; [ "$1" = "--quiet" ] && shift
case "$1" in
  list_projects) cat "$H/projects.out";;
  index_repository)
    case "$3" in */bad) echo "warn" >&2; echo "boom" >&2; echo "" >&2; exit 3;; esac
    echo "$3" >> "$H/indexed.log";;
esac
"#,
            home = home.display()
        );
        fs::write(&bin, script).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[test]
    fn find_binary_prefers_path_then_local_bin() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        assert_eq!(find_binary(OsStr::new(""), &home), None);
        let local = fake_binary(&home);
        assert_eq!(find_binary(OsStr::new(""), &home), Some(local.clone()));
        let other = t.path().join("bin");
        fs::create_dir_all(&other).unwrap();
        fs::copy(&local, other.join(BIN)).unwrap();
        assert_eq!(find_binary(other.as_os_str(), &home), Some(other.join(BIN)));
    }

    #[test]
    fn status_without_binary_skips_everything() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("root/a")).unwrap();
        let st = status(
            &t.path().join("home"),
            OsStr::new(""),
            &[repo(&t.path().join("root/a"))],
        );
        assert_eq!(st.binary, None);
        assert!(!st.mcp && !st.skill && !st.agents && !st.hooks && !st.daemon);
        assert_eq!(st.projects_error, None);
        assert_eq!(st.repos.len(), 1);
        assert!(!st.repos[0].indexed);
    }

    #[test]
    fn status_with_fake_binary() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        fake_binary(&home);
        let a = t.path().join("root/a");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(t.path().join("root/b")).unwrap();
        fs::write(
            home.join("projects.out"),
            format!(
                r#"{{"projects":[{{"name":"n","root_path":"{}","branch":"master"}}],"has_more":false}}"#,
                a.canonicalize().unwrap().display()
            ),
        )
        .unwrap();
        fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"codebase-memory-mcp":{}}}"#,
        )
        .unwrap();
        touch(&home.join(".claude/skills/codebase-memory/SKILL.md"));
        fs::write(home.join(".claude/settings.json"), USER_SETTINGS).unwrap();
        let st = status(
            &home,
            OsStr::new(""),
            &[repo(&a), repo(&t.path().join("root/b"))],
        );
        let bin = st.binary.expect("binary");
        assert_eq!(bin.version, "0.13.0");
        assert!(st.mcp && st.skill && st.hooks);
        assert!(!st.agents && !st.daemon);
        assert_eq!(st.projects_error, None);
        let indexed: Vec<bool> = st.repos.iter().map(|r| r.indexed).collect();
        assert_eq!(indexed, vec![true, false]);
    }

    #[test]
    fn status_reports_list_projects_failure() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        fake_binary(&home);
        fs::write(home.join("projects.out"), "projects: 28").unwrap();
        let a = t.path().join("root/a");
        fs::create_dir_all(&a).unwrap();
        let st = status(&home, OsStr::new(""), &[repo(&a)]);
        assert!(st.binary.is_some());
        assert!(st.projects_error.is_some());
        assert!(!st.repos[0].indexed);
    }

    #[test]
    fn index_repo_runs_the_cli() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let bin = fake_binary(&home);
        index_repo(&bin, Path::new("/r/good")).unwrap();
        let log = fs::read_to_string(home.join("indexed.log")).unwrap();
        assert_eq!(log.trim(), "/r/good");
    }

    #[test]
    fn index_repo_reports_stderr_on_failure() {
        let t = tempfile::tempdir().unwrap();
        let bin = fake_binary(&t.path().join("home"));
        assert_eq!(index_repo(&bin, Path::new("/r/bad")), Err("boom".into()));
    }
}
