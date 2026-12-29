//! The worktrees an approval needs: what the user is shown, and making them once
//! the user has agreed. The names of the repositories come from an agent, so a
//! name is only looked up among the repositories, never made part of a path.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Place;
use super::factory::Hold;
use super::result::WantedRepo;
use crate::commands::{CmdError, safe_component};
use crate::pulls;
use crate::worktree::{self, Repo, WorktreePlan};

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
    /// `detached` when it is on none: then it cannot be chosen.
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
/// another `base` if one was chosen, or the `dir` of a worktree that is there
/// and the `branch` it was shown on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PlaceChoice {
    pub repo: String,
    pub plan: Option<WorktreePlan>,
    pub base: Option<String>,
    pub dir: Option<String>,
    pub branch: Option<String>,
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

/// What jirmux makes without the user, for a task they have handed over: only new
/// branches from the default one, in the repositories the analysis has `picked`. A
/// worktree or a branch that is there may hold the user's own work.
pub fn by_rule(cards: &[PlaceCard], picked: &[String]) -> Result<Vec<PlaceChoice>, Hold> {
    let names = cards.iter().map(|c| c.repo.clone());
    let names: Vec<_> = names.filter(|n| !picked.contains(n)).collect();
    if !names.is_empty() {
        return Err(Hold::Repos { names });
    }
    let choice = |card: &PlaceCard| {
        let plan = match &card.state {
            PlaceState::New { plan } => plan,
            PlaceState::There { .. } => return Err("there is already a worktree of it".into()),
            PlaceState::Problem { message } => return Err(message.clone()),
        };
        if let WorktreePlan::AddExistingBranch { branch, .. } = plan {
            return Err(format!("the branch {branch} is already there"));
        }
        possible(plan, None)?;
        Ok(PlaceChoice {
            repo: card.repo.clone(),
            plan: Some(plan.clone()),
            base: None,
            dir: None,
            branch: None,
        })
    };
    let choice = |card| choice(card).map_err(|e| not_made(&[&card.repo], &e));
    cards.iter().map(choice).collect()
}

/// `e` may begin with the name of the repository it is about.
pub fn not_made(repos: &[&str], e: &str) -> Hold {
    let named = repos.iter().find_map(|repo| {
        let message = e.strip_prefix(repo)?.strip_prefix(": ")?;
        Some((repo.to_string(), message))
    });
    let (repo, message) = named.unwrap_or_else(|| (repos.join(", "), e));
    let message = message.into();
    Hold::Worktree { repo, message }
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
    // With the branch the user saw it on, if it was there.
    let mut trees = Vec::new();
    for (name, way) in ways {
        trees.push(match way {
            Way::There(tree) => (name, tree.path, Some(tree.branch)),
            Way::New { repo, plan, base } => {
                let path = worktree::create(repo, &plan, base);
                (name, path.map_err(|e| of(name, e.trim()))?, None)
            }
        });
    }
    // Looked at again, and last: the new ones may have taken git a while.
    let place = |(name, path, shown): (&String, PathBuf, Option<String>)| {
        let (branch, start) = head(&path).map_err(|e| of(name, &e))?;
        if shown.is_some_and(|shown| shown != branch) {
            return Err(CmdError::plan_changed());
        }
        let repo = name.clone();
        Ok(Place { repo, path, start })
    };
    trees.into_iter().map(place).collect()
}

fn of(repo: &str, e: &str) -> CmdError {
    CmdError::from(format!("{repo}: {e}"))
}

/// Where the worktree of a repository comes from, checked.
enum Way<'a> {
    There(PlaceTree),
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
            let trees: Result<_, _> = trees.iter().map(|path| tree(path)).collect();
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
    fn trees(&self, repo: &Repo) -> Result<Vec<PathBuf>, String> {
        let task = self.worktrees_root.join(self.key);
        let entries = match fs::read_dir(&task) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", task.display())),
        };
        // Of the folders with git's data: a repository's `.git` may be a link.
        let own = worktree::canon(&repo.path.join(".git"));
        let mut trees = Vec::new();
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
            let entry = entry.and_then(|e| fs::canonicalize(path.join(e.trim())).ok());
            let entry = entry.ok_or_else(|| unreadable(&path))?;
            // `<git folder>/worktrees/<name>`
            let entries = entry.parent().filter(|e| e.ends_with("worktrees"));
            if entries.and_then(Path::parent) == Some(&own) {
                trees.push(path);
            }
        }
        trees.sort();
        Ok(trees)
    }

    fn way(&'a self, choice: &'a PlaceChoice) -> Result<Way<'a>, CmdError> {
        let name = &choice.repo;
        let state = self.state(name).map_err(|e| of(name, &e))?;
        match (state, &choice.plan, &choice.dir) {
            (PlaceState::New { plan }, Some(agreed), None) if plan == *agreed => {
                let base = choice.base.as_deref();
                possible(&plan, base).map_err(|e| of(name, &e))?;
                let repo = self.repo(name)?;
                Ok(Way::New { repo, plan, base })
            }
            (_, Some(_), None) => Err(CmdError::plan_changed()),
            (state, None, Some(dir)) => {
                let trees = match state {
                    PlaceState::There { trees } => trees,
                    _ => Vec::new(),
                };
                let Some(tree) = trees.into_iter().find(|t| t.dir == *dir) else {
                    return Err(self.not_its_worktree(name, dir));
                };
                // The agent will commit to the branch the user saw, no other.
                if choice.branch.as_ref() != Some(&tree.branch) {
                    return Err(CmdError::plan_changed());
                }
                if tree.branch == worktree::DETACHED {
                    let e = format!(
                        "{} is on no branch: check one out there first",
                        tree.path.display()
                    );
                    return Err(of(name, &e));
                }
                if tree.uncommitted > 0 {
                    let e = format!("there are uncommitted changes in {}", tree.path.display());
                    return Err(of(name, &e));
                }
                Ok(Way::There(tree))
            }
            (_, None, None) => Err(of(name, "nothing is chosen for it")),
            (_, Some(_), Some(_)) => Err(of(name, "it is chosen twice")),
        }
    }

    /// One that has gone since it was shown is a stale card.
    fn not_its_worktree(&self, name: &str, dir: &str) -> CmdError {
        let task = self.worktrees_root.join(self.key);
        if safe_component(dir).is_ok() && fs::symlink_metadata(task.join(dir)).is_err() {
            return CmdError::plan_changed();
        }
        of(name, &format!("`{dir}` is not a worktree of it"))
    }
}

/// Whether the branch a new one is to start from is there.
fn possible(plan: &WorktreePlan, chosen: Option<&str>) -> Result<(), String> {
    let WorktreePlan::AddNewBranch {
        base,
        local_branches,
        ..
    } = plan
    else {
        return Ok(());
    };
    match chosen.or(base.as_deref()) {
        None => Err("choose the branch to start from".into()),
        Some(base) if !local_branches.iter().any(|b| b == base) => {
            Err(format!("there is no branch `{base}` to start from"))
        }
        Some(_) => Ok(()),
    }
}

fn tree(path: &Path) -> Result<PlaceTree, String> {
    let uncommitted = pulls::uncommitted(path);
    let uncommitted = uncommitted.map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(PlaceTree {
        dir: dir.into_owned(),
        path: path.into(),
        branch: head(path)?.0,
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

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::testing::{git, script};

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
            branch: None,
        }
    }

    fn dir(repo: &str, dir: &str, branch: &str) -> PlaceChoice {
        PlaceChoice {
            dir: Some(dir.into()),
            branch: Some(branch.into()),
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
            .make(&["api", "web"], &[dir("web", "other", "feature/K-1"), plan])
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
    fn the_rule_makes_only_new_branches() {
        let f = Fixture::new();
        let by_rule = |repo: &str, picked: &[&str]| {
            let root = f.tmp.path().join("root");
            let cards = cards(
                &wanted(&[repo]),
                Some(&root),
                "K-1",
                &f.tmp.path().join("trees"),
            );
            let picked: Vec<_> = picked.iter().map(|p| p.to_string()).collect();
            by_rule(&cards, &picked)
        };
        let held = |repo: &str, said: &str| match by_rule(repo, &[repo]) {
            Err(Hold::Worktree { repo: of, message }) => {
                assert_eq!(of, repo);
                assert!(message.contains(said), "{message}");
            }
            other => panic!("{other:?}"),
        };
        let api = by_rule("api", &["web", "api"]).unwrap();
        assert_eq!(api, [f.plan("api")]);
        let names = vec!["api".to_string()];
        assert_eq!(by_rule("api", &["web"]), Err(Hold::Repos { names }));

        // Its default branch cannot be told.
        git(&f.repo("api"), &["branch", "-m", "master", "trunk"]);
        held("api", "from");
        git(&f.repo("api"), &["branch", "-m", "trunk", "master"]);
        git(&f.repo("api"), &["branch", "K-1"]);
        held("api", "K-1 is already there");
        let web = f.tree("web", "other", "feature/K-1");
        held("web", "already a worktree");
        fs::remove_dir_all(&web).unwrap();
        held("gone", "no such repository");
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
        let choices = [f.plan("api"), dir("web", "web", "K-1")];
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
        let places = f.make(&["api"], &[dir("api", "fix", "K-1-fix")]).unwrap();
        assert_eq!(places[0].path, fix);
    }

    #[test]
    fn a_choice_has_to_fit() {
        let f = Fixture::new();
        f.tree("web", "web", "K-1");
        let api = f.plan("api");
        let web = dir("web", "web", "K-1");
        let both = ["api", "web"];
        f.refused(&both, std::slice::from_ref(&api), "web: ");
        f.refused(&both, &[api.clone(), web.clone(), web.clone()], "web: ");
        f.refused(&both, &[api.clone(), web.clone(), none("ghost")], "ghost: ");
        f.refused(&both, &[none("api"), web.clone()], "api: ");
        // A worktree, but of another repository; and a way out of the folder.
        for name in ["web", "../../root/api"] {
            f.refused(&both, &[dir("api", name, "K-1"), web.clone()], "api: ");
        }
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
    fn an_impossible_base_makes_nothing() {
        let f = Fixture::new();
        let web = |base: &str| PlaceChoice {
            base: Some(base.into()),
            ..f.plan("web")
        };
        f.refused(&["api", "web"], &[f.plan("api"), web("nope")], "web: ");
        // Without a branch to start from by default, one has to be chosen.
        git(&f.repo("web"), &["branch", "-m", "master", "trunk"]);
        f.refused(&["api", "web"], &[f.plan("api"), f.plan("web")], "web: ");
        assert!(!f.task().exists());
        f.make(&["api", "web"], &[f.plan("api"), web("trunk")])
            .unwrap();
    }

    #[test]
    fn a_worktree_on_another_branch_is_not_the_one_agreed_to() {
        let f = Fixture::new();
        let web = f.tree("web", "web", "K-1");
        let agreed = dir("web", "web", "K-1");
        let changed = |choices: &[PlaceChoice]| {
            let e = f.make(&["api", "web"], choices).unwrap_err();
            assert_eq!(e, CmdError::plan_changed());
        };
        let api = f.plan("api");
        let unsaid = PlaceChoice {
            branch: None,
            ..agreed.clone()
        };
        changed(&[api.clone(), unsaid]);
        git(&web, &["checkout", "-q", "-b", "other"]);
        changed(&[api.clone(), agreed.clone()]);
        git(&web, &["checkout", "-q", "--detach"]);
        changed(&[api.clone(), agreed.clone()]);
        assert!(!f.task().join("api").exists());
    }

    #[test]
    fn a_worktree_on_no_branch_is_refused() {
        let f = Fixture::new();
        let web = f.tree("web", "web", "K-1");
        git(&web, &["checkout", "-q", "--detach"]);
        let PlaceState::There { trees } = f.cards(&["web"]).remove(0) else {
            panic!();
        };
        assert_eq!(trees[0].branch, "detached");
        let choices = [f.plan("api"), dir("web", "web", "detached")];
        f.refused(&["api", "web"], &choices, "web: ");
        f.refused(&["api", "web"], &choices, "is on no branch");
        assert!(!f.task().join("api").exists());
    }

    #[test]
    fn a_branch_switched_while_another_worktree_is_made() {
        for order in [["api", "web"], ["web", "api"]] {
            switched_meanwhile(&order);
        }
    }

    fn switched_meanwhile(order: &[&str]) {
        let f = Fixture::new();
        f.tree("web", "web", "K-1");
        git(&f.repo("web"), &["branch", "other"]);
        let (api, agreed) = (f.plan("api"), dir("web", "web", "K-1"));
        let hooks = f.tmp.path().join("hooks");
        fs::create_dir(&hooks).unwrap();
        let head = f.repo("web").join(".git/worktrees/web/HEAD");
        let body = format!("echo 'ref: refs/heads/other' > '{}'", head.display());
        script(&hooks.join("post-checkout"), &body);
        let args = ["config", "core.hooksPath", hooks.to_str().unwrap()];
        git(&f.repo("api"), &args);
        let e = f.make(order, &[api, agreed]).unwrap_err();
        assert_eq!(e, CmdError::plan_changed());
        assert!(f.task().join("api").exists());
    }

    #[test]
    fn a_worktree_that_has_gone_is_a_stale_card() {
        let f = Fixture::new();
        f.tree("api", "api", "K-1");
        let fix = f.tree("api", "fix", "K-1-fix");
        let changed = || {
            let choice = dir("api", "fix", "K-1-fix");
            let e = f.make(&["api"], &[choice]).unwrap_err();
            assert_eq!(e, CmdError::plan_changed());
        };
        let remove = |path: &Path| {
            let args = ["worktree", "remove", path.to_str().unwrap()];
            git(&f.repo("api"), &args);
        };
        remove(&fix);
        changed();
        // With none left, one would be made.
        remove(&f.task().join("api"));
        git(&f.repo("api"), &["branch", "-D", "K-1"]);
        changed();
        assert!(!f.task().join("api").exists());
    }

    #[test]
    fn a_repository_whose_git_folder_is_a_link_has_its_worktrees() {
        for store in ["store/api.git", "store/api/.git"] {
            let f = Fixture::new();
            let store = f.tmp.path().join(store);
            fs::create_dir_all(store.parent().unwrap()).unwrap();
            fs::rename(f.repo("api").join(".git"), &store).unwrap();
            std::os::unix::fs::symlink(&store, f.repo("api").join(".git")).unwrap();
            f.tree("api", "other", "feature/K-1");
            let state = f.cards(&["api"]).remove(0);
            assert!(matches!(state, PlaceState::There { .. }), "{state:?}");
        }
    }

    #[test]
    fn a_failure_halfway_can_be_repeated() {
        let f = Fixture::new();
        // Git finds no room for the entry of the worktree.
        let entries = f.repo("web").join(".git/worktrees");
        fs::write(&entries, "").unwrap();
        let choices = [f.plan("api"), f.plan("web")];
        f.refused(&["api", "web"], &choices, "web: ");
        fs::remove_file(&entries).unwrap();
        let api = f.task().join("api");
        assert!(api.is_dir());
        let again = [dir("api", "api", "K-1"), f.plan("web")];
        let places = f.make(&["api", "web"], &again).unwrap();
        assert_eq!(places[0].path, api);
        assert!(places[1].path.is_dir());
    }

    #[test]
    fn the_start_commit_is_kept() {
        let f = Fixture::new();
        let api = f.tree("api", "api", "K-1");
        git(&api, &["commit", "-q", "--allow-empty", "-m", "the user's"]);
        let places = f.make(&["api"], &[dir("api", "api", "K-1")]).unwrap();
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
