use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use ts_rs::TS;

#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct Repo {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind")]
#[ts(export)]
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
    // Hooks may need Homebrew tools, absent from a Finder-launched PATH.
    Command::new("git")
        .env("PATH", crate::config::augmented_path())
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))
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

pub fn list_repos(root: &Path) -> Vec<Repo> {
    let mut repos: Vec<Repo> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(".git").is_dir())
        .map(|e| Repo {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path(),
        })
        .collect();
    repos.sort_by(|a, b| a.name.cmp(&b.name));
    repos
}

/// A worktree in the task's folder. `dir` may differ from the repository's
/// name, and one repository may have several.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct TaskRepo {
    pub dir: String,
    pub path: PathBuf,
    /// The repository it was made from.
    pub repo: PathBuf,
}

/// `<repo>` of a worktree's `.git` file (`gitdir: <repo>/.git/worktrees/<id>`).
fn parent_repo(worktree: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(worktree.join(".git")).ok()?;
    let mut gitdir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    if gitdir.is_relative() {
        // From the worktree (`worktree.useRelativePaths`). Canonical, since the
        // repositories of worktrees are compared.
        gitdir = canon(&worktree.join(gitdir));
    }
    let git = gitdir.parent()?.parent()?;
    (git.file_name()? == ".git").then(|| git.parent().map(Path::to_path_buf))?
}

/// The worktrees in `task_dir`, by folder name.
pub fn task_repos(task_dir: &Path) -> Vec<TaskRepo> {
    let mut out: Vec<TaskRepo> = fs::read_dir(task_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            Some(TaskRepo {
                dir: e.file_name().to_string_lossy().into_owned(),
                repo: parent_repo(&e.path())?,
                path: e.path(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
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

pub(crate) fn canon(p: &Path) -> PathBuf {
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

/// The branch new work starts from: origin's HEAD if it exists locally, else
/// `master` or `main`.
pub fn default_branch(repo: &Path) -> Option<String> {
    default_branch_of(repo, |b| branch_exists(repo, b))
}

/// The same among the branches that `fits` lets through.
pub fn default_branch_of(repo: &Path, fits: impl Fn(&str) -> bool) -> Option<String> {
    let head = git_stdout(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    );
    head.as_deref()
        .map(|h| h.strip_prefix("origin/").unwrap_or(h))
        .into_iter()
        .chain(["master", "main"])
        .find(|b| fits(b))
        .map(String::from)
}

/// What `head_info` calls no branch.
pub const DETACHED: &str = "detached";

/// The checked-out branch, unless HEAD is detached.
pub fn branch(repo: &Path) -> Option<String> {
    git_stdout(repo, &["symbolic-ref", "--short", "HEAD"])
}

/// The checked-out branch (`DETACHED` on a detached HEAD) and the HEAD commit.
/// The commit is empty when the repository has none.
pub fn head_info(repo: &Path) -> (String, String) {
    let branch = branch(repo).unwrap_or_else(|| DETACHED.to_string());
    let head = git_stdout(repo, &["rev-parse", "HEAD"]).unwrap_or_default();
    (branch, head)
}

/// Which of `keys` exist as local branches, in the order of `keys`: one
/// `show-ref` for all of them.
pub fn branches_present(repo: &Path, keys: &[String]) -> Vec<String> {
    if keys.is_empty() {
        return Vec::new();
    }
    let refs: Vec<String> = keys.iter().map(|k| format!("refs/heads/{k}")).collect();
    let mut args = vec!["show-ref"];
    args.extend(refs.iter().map(String::as_str));
    // Exit code 1 means some (or all) refs are missing; stdout still lists
    // the ones found.
    let out = match git(repo, &args) {
        Ok(out) => out,
        Err(e) => {
            eprintln!("Cannot look for branches in {}: {e}", repo.display());
            return Vec::new();
        }
    };
    if !matches!(out.status.code(), Some(0 | 1)) {
        // Killed, or no repository: told, as it looks like "no branches".
        let why = String::from_utf8_lossy(&out.stderr);
        let (repo, why) = (repo.display(), why.trim());
        eprintln!("Cannot look for branches in {repo}: {}: {why}", out.status);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let found: std::collections::HashSet<&str> = text
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    keys.iter()
        .zip(&refs)
        .filter(|(_, r)| found.contains(r.as_str()))
        .map(|(k, _)| k.clone())
        .collect()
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
                    "folder {} already exists and is not a worktree of branch {key}",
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
            reason: format!("branch {key} is already checked out at {}", p.display()),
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
        base: default_branch(&repo.path),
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
            // Bare on purpose: git checks out <branch> only when given its
            // short name; `refs/heads/<branch>` would detach HEAD.
            run_add(repo, path, &["worktree", "add", &p, branch])
        }
        WorktreePlan::AddNewBranch {
            path, branch, base, ..
        } => {
            let base = base_override
                .or(base.as_deref())
                .ok_or_else(|| "no base branch selected".to_string())?;
            if !local_branches(&repo.path).iter().any(|b| b == base) {
                return Err(format!("base branch {base} not found among local branches"));
            }
            let p = path.to_string_lossy();
            // Full ref: a bare name would resolve to a same-named tag first.
            let base_ref = format!("refs/heads/{base}");
            run_add(
                repo,
                path,
                &["worktree", "add", "-b", branch, &p, &base_ref],
            )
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
        let repos = list_repos(t.path());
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

    #[test]
    fn new_branch_starts_at_base_branch_not_same_named_tag() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["branch", "rel"]);
        git(&repo.path, &["commit", "--allow-empty", "-m", "second"]);
        git(&repo.path, &["tag", "rel"]);
        let branch_commit = git(&repo.path, &["rev-parse", "refs/heads/rel"]);
        let tag_commit = git(&repo.path, &["rev-parse", "refs/tags/rel"]);
        assert_ne!(branch_commit, tag_commit);
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        let path = create(&repo, &p, Some("rel")).unwrap();
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), branch_commit);
        assert_eq!(
            git(&path, &["symbolic-ref", "HEAD"]),
            "refs/heads/ALFAIAAS-1"
        );
    }

    #[test]
    fn existing_branch_is_checked_out_not_detached_despite_same_named_tag() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("wt");
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["branch", "ALFAIAAS-1"]);
        git(&repo.path, &["commit", "--allow-empty", "-m", "second"]);
        git(&repo.path, &["tag", "ALFAIAAS-1"]);
        let branch_commit = git(&repo.path, &["rev-parse", "refs/heads/ALFAIAAS-1"]);
        let p = plan(&repo, "ALFAIAAS-1", &root).unwrap();
        let path = create(&repo, &p, None).unwrap();
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), branch_commit);
        assert_eq!(
            git(&path, &["symbolic-ref", "HEAD"]),
            "refs/heads/ALFAIAAS-1"
        );
    }

    #[test]
    fn head_info_on_branch_and_detached() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        let sha = git(&repo.path, &["rev-parse", "HEAD"]);
        assert_eq!(head_info(&repo.path), ("master".to_string(), sha.clone()));
        git(&repo.path, &["checkout", "--detach"]);
        assert_eq!(head_info(&repo.path), ("detached".to_string(), sha));
    }

    #[test]
    fn branches_present_returns_found_keys() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        git(&repo.path, &["branch", "A-2"]);
        git(&repo.path, &["branch", "feature/A-1"]);
        let keys = ["A-1".to_string(), "A-2".to_string()];
        assert_eq!(branches_present(&repo.path, &keys), vec!["A-2"]);
        assert!(branches_present(&repo.path, &[]).is_empty());
    }

    /// Git writes such paths with `worktree.useRelativePaths`.
    #[test]
    fn worktrees_with_relative_paths_have_one_repository() {
        let t = TempDir::new().unwrap();
        let repo = init_repo(t.path(), "a", "master");
        let task = t.path().join("wt/K-1");
        for name in ["one", "two"] {
            let path = task.join(name);
            let args = ["worktree", "add", "-b", name, path.to_str().unwrap()];
            git(&repo.path, &args);
            let relative = format!("gitdir: ../../../a/.git/worktrees/{name}");
            fs::write(path.join(".git"), relative).unwrap();
        }
        let repos: Vec<_> = task_repos(&task).into_iter().map(|r| r.repo).collect();
        assert_eq!(repos, [canon(&repo.path), canon(&repo.path)]);
    }
}
