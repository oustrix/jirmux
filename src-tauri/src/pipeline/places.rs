//! The worktrees an approval needs: what the user is shown, and making them once
//! the user has agreed. The names of the repositories come from an agent, so a
//! name is only looked up among the repositories, never made part of a path.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Place;
use super::result::WantedRepo;
use crate::commands::{CmdError, safe_component};
use crate::pulls;
use crate::worktree::{self, Repo, TaskRepo, WorktreePlan};

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum PlaceState {
    /// A worktree will be made: `AddNewBranch` or `AddExistingBranch`.
    New { plan: WorktreePlan },
    /// The task has worktrees of the repository, one or several.
    There { trees: Vec<PlaceTree> },
    /// It cannot be approved. The message names the repository.
    Problem { message: String },
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PlaceTree {
    pub dir: String,
    pub path: PathBuf,
    /// `detached` when it is on none.
    pub branch: String,
    /// How many files. With any, it cannot be chosen.
    #[ts(type = "number")]
    pub uncommitted: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PlaceCard {
    pub repo: String,
    pub why: String,
    pub state: PlaceState,
}

/// What the user agreed to for one repository: the `plan` that was shown, with
/// another `base` if one was chosen, or the `dir` of a worktree that is there.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PlaceChoice {
    pub repo: String,
    pub plan: Option<WorktreePlan>,
    pub base: Option<String>,
    pub dir: Option<String>,
}

/// Those the run has no worktree of yet. The others keep theirs and are not
/// looked at again: the Implementer may be in the middle of its work there.
pub fn missing(wanted: &[WantedRepo], places: &[Place]) -> Vec<WantedRepo> {
    let there = |w: &&WantedRepo| places.iter().any(|p| p.repo == w.name);
    wanted.iter().filter(|w| !there(w)).cloned().collect()
}

pub fn cards(
    wanted: &[WantedRepo],
    root: Option<&Path>,
    key: &str,
    worktrees_root: &Path,
) -> Vec<PlaceCard> {
    let ground = Ground::new(root, key, worktrees_root);
    let card = |w: &WantedRepo| PlaceCard {
        repo: w.name.clone(),
        why: w.why.clone(),
        state: ground.state(&w.name).unwrap_or_else(|e| {
            let message = format!("{}: {e}", w.name);
            PlaceState::Problem { message }
        }),
    };
    wanted.iter().map(card).collect()
}

/// Makes the worktrees that are missing, once everything the user agreed to was
/// found to hold still. A failure halfway keeps those already made: the next
/// `cards` show them as there.
pub fn make(
    wanted: &[WantedRepo],
    choices: &[PlaceChoice],
    root: Option<&Path>,
    key: &str,
    worktrees_root: &Path,
) -> Result<Vec<Place>, CmdError> {
    let ground = Ground::new(root, key, worktrees_root);
    if let Some(other) = choices
        .iter()
        .find(|c| !wanted.iter().any(|w| w.name == c.repo))
    {
        return Err(of(&other.repo, "this repository is not asked for"));
    }
    let mut ways = Vec::new();
    for w in wanted {
        let mut own = choices.iter().filter(|c| c.repo == w.name);
        let choice = match (own.next(), own.next()) {
            (Some(choice), None) => choice,
            (None, _) => return Err(of(&w.name, "nothing is chosen for it")),
            _ => return Err(of(&w.name, "it is chosen twice")),
        };
        ways.push((&w.name, ground.way(choice)?));
    }
    let mut places = Vec::new();
    for (name, way) in ways {
        let path = match way {
            Way::There(path) => path,
            Way::New { repo, plan, base } => {
                worktree::create(repo, &plan, base).map_err(|e| of(name, e.trim()))?
            }
        };
        let start = head(&path).map_err(|e| of(name, &e))?.1;
        places.push(Place {
            repo: name.clone(),
            path,
            start,
        });
    }
    Ok(places)
}

fn of(repo: &str, e: &str) -> CmdError {
    CmdError::from(format!("{repo}: {e}"))
}

/// Where the worktree of a repository comes from, checked.
enum Way<'a> {
    There(PathBuf),
    New {
        repo: &'a Repo,
        plan: WorktreePlan,
        base: Option<&'a str>,
    },
}

struct Ground<'a> {
    root: Option<&'a Path>,
    repos: Vec<Repo>,
    key: &'a str,
    worktrees_root: &'a Path,
}

impl<'a> Ground<'a> {
    fn new(root: Option<&'a Path>, key: &'a str, worktrees_root: &'a Path) -> Self {
        Ground {
            root,
            repos: root.map(worktree::list_repos).unwrap_or_default(),
            key,
            worktrees_root,
        }
    }

    fn repo(&self, name: &str) -> Result<&Repo, String> {
        let root = self
            .root
            .ok_or("the folder with the repositories is not set")?;
        let mut repos = self.repos.iter();
        repos
            .find(|r| r.name == name)
            .ok_or_else(|| format!("there is no such repository in {}", root.display()))
    }

    /// Never `Problem`: that is the error, without the name.
    fn state(&self, name: &str) -> Result<PlaceState, String> {
        safe_component(self.key)?;
        let repo = self.repo(name)?;
        let trees = self.trees(repo)?;
        if !trees.is_empty() {
            let trees: Result<_, _> = trees.into_iter().map(tree).collect();
            return Ok(PlaceState::There { trees: trees? });
        }
        match worktree::plan(repo, self.key, self.worktrees_root)? {
            WorktreePlan::Conflict { reason } => Err(reason),
            // It has appeared since, or is not to be read.
            WorktreePlan::Reuse { path } => Err(unreadable(&path)),
            WorktreePlan::AddNewBranch { local_branches, .. } if local_branches.is_empty() => {
                Err("it has no branch to start from".into())
            }
            plan => Ok(PlaceState::New { plan }),
        }
    }

    /// The task's worktrees of the repository. A folder that cannot be read may
    /// be one of them, and passing it over would make another beside it.
    fn trees(&self, repo: &Repo) -> Result<Vec<TaskRepo>, String> {
        let task = self.worktrees_root.join(self.key);
        let entries = match fs::read_dir(&task) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", task.display())),
        };
        for entry in entries {
            let path = entry
                .map_err(|e| format!("{}: {e}", task.display()))?
                .path();
            let git = path.join(".git");
            match fs::metadata(&git) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => continue,
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    continue;
                }
                Err(_) => return Err(unreadable(&path)),
            }
            let text = fs::read_to_string(&git).map_err(|_| unreadable(&path))?;
            // Its entry in the repository, gone when that was moved.
            let entry = text.trim().strip_prefix("gitdir:");
            if !entry.is_some_and(|e| path.join(e.trim()).is_dir()) {
                return Err(unreadable(&path));
            }
        }
        let own = worktree::canon(&repo.path);
        let mut trees = worktree::task_repos(&task);
        trees.retain(|t| worktree::canon(&t.repo) == own);
        Ok(trees)
    }

    fn way(&'a self, choice: &'a PlaceChoice) -> Result<Way<'a>, CmdError> {
        let name = &choice.repo;
        let state = self.state(name).map_err(|e| of(name, &e))?;
        match (state, &choice.plan, &choice.dir) {
            (PlaceState::New { plan }, Some(agreed), None) if plan == *agreed => Ok(Way::New {
                repo: self.repo(name)?,
                plan,
                base: choice.base.as_deref(),
            }),
            (_, Some(_), None) => Err(CmdError::plan_changed()),
            (PlaceState::There { trees }, None, Some(dir)) => {
                let Some(tree) = trees.into_iter().find(|t| t.dir == *dir) else {
                    return Err(of(name, &not_its_worktree(dir)));
                };
                if tree.uncommitted > 0 {
                    let e = format!("there are uncommitted changes in {}", tree.path.display());
                    return Err(of(name, &e));
                }
                Ok(Way::There(tree.path))
            }
            (_, None, Some(dir)) => Err(of(name, &not_its_worktree(dir))),
            (_, None, None) => Err(of(name, "nothing is chosen for it")),
            (_, Some(_), Some(_)) => Err(of(name, "it is chosen twice")),
        }
    }
}

fn tree(tree: TaskRepo) -> Result<PlaceTree, String> {
    let uncommitted = pulls::uncommitted(&tree.path);
    let uncommitted = uncommitted.map_err(|e| format!("{}: {e}", tree.path.display()))?;
    Ok(PlaceTree {
        branch: head(&tree.path)?.0,
        dir: tree.dir,
        path: tree.path,
        uncommitted,
    })
}

/// The branch and the commit, which there has to be.
fn head(worktree: &Path) -> Result<(String, String), String> {
    let (branch, commit) = worktree::head_info(worktree);
    if commit.is_empty() {
        return Err(format!("{} has no commit", worktree.display()));
    }
    Ok((branch, commit))
}

fn unreadable(path: &Path) -> String {
    format!("the worktree {} cannot be read", path.display())
}

fn not_its_worktree(dir: &str) -> String {
    format!("`{dir}` is not a worktree of it")
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::testing::git;

    struct Fixture {
        tmp: tempfile::TempDir,
    }

    impl Fixture {
        /// With the repositories `api` and `web`.
        fn new() -> Fixture {
            let tmp = tempfile::tempdir().unwrap();
            for name in ["api", "web"] {
                let dir = tmp.path().join("root").join(name);
                fs::create_dir_all(&dir).unwrap();
                git(&dir, &["init", "-q", "-b", "master"]);
                git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
            }
            Fixture { tmp }
        }

        fn repo(&self, name: &str) -> PathBuf {
            self.tmp.path().join("root").join(name)
        }

        fn task(&self) -> PathBuf {
            self.tmp.path().join("trees/K-1")
        }

        /// A worktree made by hand, in a folder of its own name.
        fn tree(&self, repo: &str, dir: &str, branch: &str) -> PathBuf {
            let path = self.task().join(dir);
            let args = ["worktree", "add", "-q", "-b", branch];
            let args = [&args[..], &[path.to_str().unwrap()]].concat();
            git(&self.repo(repo), &args);
            path
        }

        fn cards(&self, repos: &[&str]) -> Vec<PlaceState> {
            let root = self.tmp.path().join("root");
            let trees = self.tmp.path().join("trees");
            let cards = cards(&wanted(repos), Some(&root), "K-1", &trees);
            let names: Vec<_> = cards.iter().map(|c| c.repo.as_str()).collect();
            assert_eq!(names, repos);
            cards.into_iter().map(|c| c.state).collect()
        }

        fn problem(&self, repo: &str) -> String {
            match self.cards(&[repo]).remove(0) {
                PlaceState::Problem { message } => message,
                other => panic!("{other:?}"),
            }
        }

        fn plan(&self, repo: &str) -> PlaceChoice {
            match self.cards(&[repo]).remove(0) {
                PlaceState::New { plan } => PlaceChoice {
                    plan: Some(plan),
                    ..none(repo)
                },
                other => panic!("{other:?}"),
            }
        }

        fn make(&self, repos: &[&str], choices: &[PlaceChoice]) -> Result<Vec<Place>, CmdError> {
            let root = self.tmp.path().join("root");
            let trees = self.tmp.path().join("trees");
            make(&wanted(repos), choices, Some(&root), "K-1", &trees)
        }

        #[track_caller]
        fn refused(&self, repos: &[&str], choices: &[PlaceChoice], said: &str) {
            let e = self.make(repos, choices).unwrap_err();
            assert_eq!(e.code, "error");
            assert!(e.message.contains(said), "{}", e.message);
        }
    }

    fn wanted(repos: &[&str]) -> Vec<WantedRepo> {
        let wanted = |name: &&str| WantedRepo {
            name: name.to_string(),
            why: "why".into(),
        };
        repos.iter().map(wanted).collect()
    }

    fn none(repo: &str) -> PlaceChoice {
        PlaceChoice {
            repo: repo.into(),
            plan: None,
            base: None,
            dir: None,
        }
    }

    fn dir(repo: &str, dir: &str) -> PlaceChoice {
        PlaceChoice {
            dir: Some(dir.into()),
            ..none(repo)
        }
    }

    #[test]
    fn a_new_and_an_existing_worktree() {
        let f = Fixture::new();
        let other = f.tree("web", "other", "feature/K-1");
        let there = PlaceState::There {
            trees: vec![PlaceTree {
                dir: "other".into(),
                path: other.clone(),
                branch: "feature/K-1".into(),
                uncommitted: 0,
            }],
        };
        let plan = f.plan("api");
        let Some(WorktreePlan::AddNewBranch { base, .. }) = &plan.plan else {
            panic!("{plan:?}");
        };
        assert_eq!(base.as_deref(), Some("master"));
        assert_eq!(f.cards(&["web"]), [there]);
        let places = f
            .make(&["api", "web"], &[dir("web", "other"), plan])
            .unwrap();
        let place = |repo: &str, path: PathBuf| Place {
            repo: repo.into(),
            path,
            start: git(&f.repo(repo), &["rev-parse", "master"]),
        };
        let api = f.task().join("api");
        assert_eq!(places, [place("api", api.clone()), place("web", other)]);
        assert_eq!(git(&api, &["symbolic-ref", "--short", "HEAD"]), "K-1");
    }

    #[test]
    fn a_branch_that_exists_and_another_base() {
        let f = Fixture::new();
        git(&f.repo("api"), &["branch", "K-1"]);
        git(&f.repo("web"), &["branch", "develop"]);
        git(
            &f.repo("web"),
            &["commit", "-q", "--allow-empty", "-m", "second"],
        );
        let web = PlaceChoice {
            base: Some("develop".into()),
            ..f.plan("web")
        };
        let api = f.plan("api");
        assert!(matches!(
            api.plan,
            Some(WorktreePlan::AddExistingBranch { .. })
        ));
        let places = f.make(&["api", "web"], &[api, web]).unwrap();
        assert_eq!(
            places[1].start,
            git(&f.repo("web"), &["rev-parse", "develop"])
        );
    }

    #[test]
    fn uncommitted_work_blocks() {
        let f = Fixture::new();
        // The user may have set git not to list new files.
        git(
            &f.repo("web"),
            &["config", "status.showUntrackedFiles", "no"],
        );
        let web = f.tree("web", "web", "K-1");
        fs::write(web.join("new"), "x").unwrap();
        let PlaceState::There { trees } = f.cards(&["web"]).remove(0) else {
            panic!();
        };
        assert_eq!(trees[0].uncommitted, 1);
        let choices = [f.plan("api"), dir("web", "web")];
        f.refused(&["api", "web"], &choices, "web: ");
        assert!(!f.task().join("api").exists());
    }

    #[test]
    fn an_unknown_repository_is_named() {
        let f = Fixture::new();
        // Neither a folder nor a path will do.
        fs::create_dir(f.repo("ghost")).unwrap();
        for name in ["ghost", "../root/api", "api/", "API", "."] {
            assert!(f.problem(name).contains(name));
            f.refused(&[name], &[none(name)], name);
        }
        let trees = f.tmp.path().join("trees");
        let card = cards(&wanted(&["ghost"]), None, "K-1", &trees).remove(0);
        let PlaceState::Problem { message } = card.state else {
            panic!("{card:?}");
        };
        assert!(message.contains("ghost"), "{message}");
        let root = f.tmp.path().join("root");
        for key in ["..", "../K-1", ""] {
            let card = cards(&wanted(&["api"]), Some(&root), key, &trees).remove(0);
            assert!(matches!(card.state, PlaceState::Problem { .. }), "{key}");
        }
    }

    #[test]
    fn several_worktrees_need_a_choice() {
        let f = Fixture::new();
        f.tree("api", "api", "K-1");
        let fix = f.tree("api", "fix", "K-1-fix");
        // What is not chosen does not matter.
        fs::write(f.task().join("api/new"), "x").unwrap();
        let PlaceState::There { trees } = f.cards(&["api"]).remove(0) else {
            panic!();
        };
        let dirs: Vec<_> = trees.iter().map(|t| t.dir.as_str()).collect();
        assert_eq!(dirs, ["api", "fix"]);
        f.refused(&["api"], &[none("api")], "api: ");
        let places = f.make(&["api"], &[dir("api", "fix")]).unwrap();
        assert_eq!(places[0].path, fix);
    }

    #[test]
    fn a_choice_has_to_fit() {
        let f = Fixture::new();
        f.tree("web", "web", "K-1");
        let api = f.plan("api");
        let web = dir("web", "web");
        let both = ["api", "web"];
        f.refused(&both, std::slice::from_ref(&api), "web: ");
        f.refused(&both, &[api.clone(), web.clone(), web.clone()], "web: ");
        f.refused(&both, &[api.clone(), web.clone(), none("ghost")], "ghost: ");
        f.refused(&both, &[none("api"), web.clone()], "api: ");
        // A worktree, but of another repository; and a way out of the folder.
        for name in ["web", "../../root/api", "nothing"] {
            f.refused(&both, &[dir("api", name), web.clone()], "api: ");
        }
        f.refused(&both, &[api.clone(), dir("web", "api")], "web: ");
        assert!(!f.task().join("api").exists());
        f.make(&both, &[api, web]).unwrap();
    }

    #[test]
    fn a_changed_plan_is_refused() {
        let f = Fixture::new();
        let (api, web) = (f.plan("api"), f.plan("web"));
        let changed = |choices: &[PlaceChoice]| {
            let e = f.make(&["api", "web"], choices).unwrap_err();
            assert_eq!(e, CmdError::plan_changed());
            assert!(!f.task().join("api").exists());
        };
        git(&f.repo("web"), &["branch", "K-1"]);
        changed(&[api.clone(), web.clone()]);
        // A worktree has appeared where one was to be made.
        f.tree("web", "other", "feature/K-1");
        changed(&[api, web]);
    }

    #[test]
    fn a_failure_halfway_can_be_repeated() {
        let f = Fixture::new();
        let web = PlaceChoice {
            base: Some("nope".into()),
            ..f.plan("web")
        };
        f.refused(&["api", "web"], &[f.plan("api"), web], "web: ");
        let api = f.task().join("api");
        assert!(api.is_dir());
        let again = [dir("api", "api"), f.plan("web")];
        let places = f.make(&["api", "web"], &again).unwrap();
        assert_eq!(places[0].path, api);
        assert!(places[1].path.is_dir());
    }

    #[test]
    fn the_start_commit_is_kept() {
        let f = Fixture::new();
        let api = f.tree("api", "api", "K-1");
        git(&api, &["commit", "-q", "--allow-empty", "-m", "the user's"]);
        let places = f.make(&["api"], &[dir("api", "api")]).unwrap();
        assert_eq!(places[0].start, git(&api, &["rev-parse", "HEAD"]));
        assert_ne!(
            places[0].start,
            git(&f.repo("api"), &["rev-parse", "master"])
        );
    }

    #[test]
    fn what_cannot_be_read_is_a_problem() {
        let f = Fixture::new();
        let other = f.tree("api", "other", "feature/K-1");
        let git_file = other.join(".git");
        let text = fs::read_to_string(&git_file).unwrap();
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        };
        for path in [&git_file, &other, &f.task()] {
            mode(path, 0o000);
            let said = f.problem("api");
            mode(path, 0o755);
            assert!(said.starts_with("api: "), "{said}");
        }
        // Its repository was moved; its entry there is gone.
        for text in ["gitdir: /nowhere/api/.git/worktrees/other", "nonsense"] {
            fs::write(&git_file, text).unwrap();
            assert!(f.problem("api").contains("other"));
        }
        fs::write(&git_file, text).unwrap();
        fs::write(f.repo("api").join(".git/worktrees/other/HEAD"), "nonsense").unwrap();
        assert!(f.problem("api").starts_with("api: "));
        // The folder is taken.
        fs::create_dir_all(f.task().join("web")).unwrap();
        assert!(f.problem("web").contains("already exists"));
    }

    #[test]
    fn a_repository_without_commits_is_a_problem() {
        let f = Fixture::new();
        let dir = f.repo("empty");
        fs::create_dir(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "master"]);
        assert!(f.problem("empty").contains("empty: "));
    }

    /// Git writes such a path with `worktree.useRelativePaths`.
    #[test]
    fn a_worktree_with_a_relative_path_is_found() {
        let f = Fixture::new();
        let other = f.tree("api", "other", "feature/K-1");
        let relative = "gitdir: ../../../root/api/.git/worktrees/other";
        fs::write(other.join(".git"), relative).unwrap();
        let state = f.cards(&["api"]).remove(0);
        assert!(matches!(state, PlaceState::There { .. }), "{state:?}");
    }
}
