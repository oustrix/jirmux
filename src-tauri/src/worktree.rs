use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Serialize, Clone, Debug)]
pub struct Repo {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind")]
pub enum WorktreePlan {
    Reuse {
        path: PathBuf,
    },
    AddExistingBranch {
        path: PathBuf,
        branch: String,
    },
    AddNewBranch {
        path: PathBuf,
        branch: String,
        base: Option<String>,
        local_branches: Vec<String>,
    },
    Conflict {
        reason: String,
    },
}

fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    // Finder-launched apps get a minimal PATH; hooks may need Homebrew tools.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    dirs.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(dirs).unwrap_or(path);
    Command::new("git")
        .env("PATH", path)
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("не удалось запустить git: {e}"))
}

fn git_ok(repo: &Path, args: &[&str]) -> bool {
    git(repo, args).map(|o| o.status.success()).unwrap_or(false)
}

fn git_stdout(repo: &Path, args: &[&str]) -> Option<String> {
    let o = git(repo, args).ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

pub fn list_repos(roots: &[PathBuf]) -> Vec<Repo> {
    let mut repos = Vec::new();
    for root in roots {
        let Ok(rd) = fs::read_dir(root) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.join(".git").is_dir() {
                repos.push(Repo {
                    name: e.file_name().to_string_lossy().into_owned(),
                    path,
                });
            }
        }
    }
    repos.sort_by(|a, b| a.name.cmp(&b.name));
    repos
}

/// Variant name as the frontend sees it (`kind` tag).
pub fn plan_kind(plan: &WorktreePlan) -> &'static str {
    match plan {
        WorktreePlan::Reuse { .. } => "Reuse",
        WorktreePlan::AddExistingBranch { .. } => "AddExistingBranch",
        WorktreePlan::AddNewBranch { .. } => "AddNewBranch",
        WorktreePlan::Conflict { .. } => "Conflict",
    }
}

/// (path, branch ref) of every entry in `git worktree list --porcelain`.
fn worktree_entries(repo: &Path) -> Result<Vec<(PathBuf, Option<String>)>, String> {
    let o = git(repo, &["worktree", "list", "--porcelain"])?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&o.stdout);
    let mut out: Vec<(PathBuf, Option<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            out.push((PathBuf::from(p), None));
        } else if let Some(b) = line.strip_prefix("branch ")
            && let Some(last) = out.last_mut()
        {
            last.1 = Some(b.to_string());
        }
    }
    Ok(out)
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn local_branches(repo: &Path) -> Vec<String> {
    git_stdout(repo, &["show-ref", "--heads"])
        .map(|s| {
            s.lines()
                .filter_map(|l| l.split_whitespace().nth(1))
                .filter_map(|r| r.strip_prefix("refs/heads/"))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn branch_exists(repo: &Path, name: &str) -> bool {
    git_ok(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
}

fn pick_base(repo: &Path) -> Option<String> {
    if let Some(head) = git_stdout(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let local = head.strip_prefix("origin/").unwrap_or(&head);
        if branch_exists(repo, local) {
            return Some(local.to_string());
        }
    }
    ["master", "main"]
        .into_iter()
        .find(|b| branch_exists(repo, b))
        .map(String::from)
}

pub fn plan(repo: &Repo, key: &str, worktrees_root: &Path) -> Result<WorktreePlan, String> {
    let path = worktrees_root.join(key).join(&repo.name);
    let branch_ref = format!("refs/heads/{key}");
    let entries = worktree_entries(&repo.path)?;

    if path.exists() {
        let cp = canon(&path);
        let ok = entries
            .iter()
            .any(|(p, b)| canon(p) == cp && b.as_deref() == Some(&branch_ref));
        return Ok(if ok {
            WorktreePlan::Reuse { path }
        } else {
            WorktreePlan::Conflict {
                reason: format!(
                    "папка {} уже существует и это не worktree ветки {key}",
                    path.display()
                ),
            }
        });
    }

    if let Some((p, _)) = entries
        .iter()
        .find(|(_, b)| b.as_deref() == Some(&branch_ref))
    {
        return Ok(WorktreePlan::Conflict {
            reason: format!("ветка {key} уже выгружена в {}", p.display()),
        });
    }

    if branch_exists(&repo.path, key) {
        return Ok(WorktreePlan::AddExistingBranch {
            path,
            branch: key.to_string(),
        });
    }

    Ok(WorktreePlan::AddNewBranch {
        path,
        branch: key.to_string(),
        base: pick_base(&repo.path),
        local_branches: local_branches(&repo.path),
    })
}

fn run_add(repo: &Repo, path: &Path, args: &[&str]) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let o = git(&repo.path, args)?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    Ok(path.to_path_buf())
}

pub fn create(
    repo: &Repo,
    plan: &WorktreePlan,
    base_override: Option<&str>,
) -> Result<PathBuf, String> {
    match plan {
        WorktreePlan::Reuse { path } => Ok(path.clone()),
        WorktreePlan::AddExistingBranch { path, branch } => {
            let p = path.to_string_lossy();
            run_add(repo, path, &["worktree", "add", &p, branch])
        }
        WorktreePlan::AddNewBranch {
            path, branch, base, ..
        } => {
            let base = base_override
                .or(base.as_deref())
                .ok_or_else(|| "не выбрана базовая ветка".to_string())?;
            if !local_branches(&repo.path).iter().any(|b| b == base) {
                return Err(format!("базовая ветка {base} не найдена среди локальных"));
            }
            let p = path.to_string_lossy();
            run_add(repo, path, &["worktree", "add", "-b", branch, &p, base])
        }
        WorktreePlan::Conflict { reason } => Err(reason.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_repo(parent: &Path, name: &str, branch: &str) -> Repo {
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-b", branch]);
        git(&path, &["commit", "--allow-empty", "-m", "init"]);
        Repo {
            name: name.into(),
            path,
        }
    }

    #[test]
    fn lists_only_real_repos() {
        let t = TempDir::new().unwrap();
        let a = init_repo(t.path(), "a", "master");
        fs::create_dir(t.path().join("b")).unwrap();
        git(
            &a.path,
            &[
                "worktree",
                "add",
                "-b",
                "wt",
                t.path().join("c").to_str().unwrap(),
            ],
        );
        let repos = list_repos(&[t.path().to_path_buf()]);
        let names: Vec<_> = repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a"]);
    }

    #[test]
    fn plans_new_branch_from_master() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        assert_eq!(
            p,
            WorktreePlan::AddNewBranch {
                path: root.join("ALFAIAAS-1/a"),
                branch: "ALFAIAAS-1".into(),
                base: Some("master".into()),
                local_branches: vec!["master".into()],
            }
        );
        let path = create(&repo, &p, None).unwrap();
        assert!(path.is_dir());
        assert_eq!(
            git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "ALFAIAAS-1"
        );
    }

    #[test]
    fn prefers_origin_head() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["branch", "develop"]);
        git(
            &repo.path,
            &["update-ref", "refs/remotes/origin/develop", "develop"],
        );
        git(
            &repo.path,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        match plan(&repo, "ALFAIAAS-1", &t.path().join("wt")).unwrap() {
            WorktreePlan::AddNewBranch { base, .. } => assert_eq!(base, Some("develop".into())),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn plans_existing_branch() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["branch", "ALFAIAAS-1"]);
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        assert_eq!(
            p,
            WorktreePlan::AddExistingBranch {
                path: root.join("ALFAIAAS-1/a"),
                branch: "ALFAIAAS-1".into()
            }
        );
        let path = create(&repo, &p, None).unwrap();
        assert_eq!(
            git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "ALFAIAAS-1"
        );
    }

    #[test]
    fn reuse_after_create() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        let path = create(&repo, &p, None).unwrap();
        assert_eq!(
            plan(&repo, "ALFAIAAS-1", &root).unwrap(),
            WorktreePlan::Reuse { path }
        );
    }

    #[test]
    fn conflict_when_branch_checked_out_in_main() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["checkout", "-b", "ALFAIAAS-1"]);
        match plan(&repo, "ALFAIAAS-1", &t.path().join("wt")).unwrap() {
            WorktreePlan::Conflict { reason } => {
                let main = fs::canonicalize(&repo.path).unwrap();
                assert!(reason.contains(main.to_str().unwrap()), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn conflict_when_branch_checked_out_in_other_worktree() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        let other = t.path().join("elsewhere");
        git(
            &repo.path,
            &[
                "worktree",
                "add",
                "-b",
                "ALFAIAAS-1",
                other.to_str().unwrap(),
            ],
        );
        match plan(&repo, "ALFAIAAS-1", &t.path().join("wt")).unwrap() {
            WorktreePlan::Conflict { reason } => {
                let o = fs::canonicalize(&other).unwrap();
                assert!(reason.contains(o.to_str().unwrap()), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn conflict_when_path_is_plain_dir() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        fs::create_dir_all(root.join("ALFAIAAS-1/a")).unwrap();
        assert!(matches!(
            plan(&repo, "ALFAIAAS-1", &root).unwrap(),
            WorktreePlan::Conflict { .. }
        ));
    }

    #[test]
    fn no_base_available() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "trunk");
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        assert_eq!(
            p,
            WorktreePlan::AddNewBranch {
                path: root.join("ALFAIAAS-1/a"),
                branch: "ALFAIAAS-1".into(),
                base: None,
                local_branches: vec!["trunk".into()],
            }
        );
        assert!(create(&repo, &p, None).is_err());
        assert!(create(&repo, &p, Some("--orphan")).is_err());
        assert!(create(&repo, &p, Some("nope")).is_err());
        assert!(!root.join("ALFAIAAS-1/a").exists());
        let path = create(&repo, &p, Some("trunk")).unwrap();
        assert_eq!(
            git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "ALFAIAAS-1"
        );
    }
}
