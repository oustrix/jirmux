//! Facts jirmux gathers without an LLM: where past work on related tasks
//! happened, and what each repository looks like right now.

use super::store::RepoMeta;
use crate::code_index::IndexedProject;
use crate::worktree::{self, Repo, canon};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// Repositories where this task already has a worktree.
    pub own: Vec<String>,
    /// Repository -> keys of related tasks that have a worktree or a branch
    /// `<KEY>` in it.
    pub related: BTreeMap<String, Vec<String>>,
}

pub fn history(
    worktrees_root: &Path,
    repos: &[Repo],
    key: &str,
    related_keys: &[String],
) -> History {
    let has_worktree = |k: &str, repo: &Repo| worktrees_root.join(k).join(&repo.name).is_dir();
    // `branches_present` spawns git; one thread per repo keeps a big root quick.
    let per_repo: Vec<(bool, Vec<String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = repos
            .iter()
            .map(|r| {
                scope.spawn(move || {
                    let branches = worktree::branches_present(&r.path, related_keys);
                    let keys = related_keys
                        .iter()
                        .filter(|k| has_worktree(k, r) || branches.contains(k))
                        .cloned()
                        .collect();
                    (has_worktree(key, r), keys)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut out = History::default();
    for (r, (own, keys)) in repos.iter().zip(per_repo) {
        if own {
            out.own.push(r.name.clone());
        }
        if !keys.is_empty() {
            out.related.insert(r.name.clone(), keys);
        }
    }
    out
}

/// Code index projects by canonical root path.
pub type Index = HashMap<PathBuf, IndexedProject>;

/// Canonicalizes every root once; for a root listed twice the first wins.
pub fn index_by_path(projects: Vec<IndexedProject>) -> Index {
    let mut index = Index::new();
    for p in projects {
        index.entry(canon(&p.root_path)).or_insert(p);
    }
    index
}

/// The index project of `repo`, matched by canonical path.
pub fn index_project<'a>(repo: &Repo, index: &'a Index) -> Option<&'a IndexedProject> {
    index.get(&canon(&repo.path))
}

/// The repository as it is checked out now, with its index project.
/// `why`: the selection step's reason (already trimmed); empty means none.
pub fn repo_meta(repo: &Repo, index: &Index, why: &str) -> RepoMeta {
    let (branch, head) = worktree::head_info(&repo.path);
    let project = index_project(repo, index);
    RepoMeta {
        name: repo.name.clone(),
        branch,
        head,
        default_branch: worktree::default_branch(&repo.path),
        indexed: project.is_some(),
        index_project: project.map(|p| p.name.clone()),
        indexed_branch: project.and_then(|p| p.branch.clone()),
        why: Some(why.to_string()).filter(|w| !w.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    fn init_repo(parent: &Path, name: &str) -> Repo {
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-b", "master"]);
        git(&path, &["commit", "--allow-empty", "-m", "init"]);
        Repo {
            name: name.into(),
            path,
        }
    }

    #[test]
    fn history_finds_own_and_related_worktrees_and_branches() {
        let t = tempfile::tempdir().unwrap();
        let a = init_repo(t.path(), "a");
        let b = init_repo(t.path(), "b");
        let c = init_repo(t.path(), "c");
        let wt = t.path().join("wt");
        fs::create_dir_all(wt.join("A-1/a")).unwrap();
        fs::create_dir_all(wt.join("A-2/b")).unwrap();
        git(&b.path, &["branch", "A-3"]);
        git(&b.path, &["branch", "A-2"]);
        let related = ["A-2".to_string(), "A-3".to_string()];
        let h = history(&wt, &[a, b, c], "A-1", &related);
        assert_eq!(h.own, vec!["a"]);
        assert_eq!(h.related.len(), 1);
        assert_eq!(h.related["b"], vec!["A-2", "A-3"]);
    }

    #[test]
    fn repo_meta_marks_index_branch() {
        let t = tempfile::tempdir().unwrap();
        let a = init_repo(t.path(), "a");
        let b = init_repo(t.path(), "b");
        let index = index_by_path(vec![IndexedProject {
            name: "tmp-a".into(),
            root_path: a.path.clone(),
            branch: Some("feature/X".into()),
        }]);
        let ma = repo_meta(&a, &index, "");
        assert_eq!(ma.branch, "master");
        assert_eq!(ma.head.len(), 40);
        assert_eq!(ma.default_branch.as_deref(), Some("master"));
        assert!(ma.indexed);
        assert_eq!(ma.index_project.as_deref(), Some("tmp-a"));
        assert_eq!(ma.indexed_branch.as_deref(), Some("feature/X"));
        let mb = repo_meta(&b, &index, "");
        assert!(!mb.indexed);
        assert_eq!(mb.index_project, None);
        assert_eq!(mb.indexed_branch, None);
    }
}
