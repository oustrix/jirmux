//! How far a task's branches have got: what is to be pushed, and the pull
//! requests on the way to the default branch. Read with git from what the last
//! fetch brought; pull requests that are not merged come from `seen`.

pub mod push;
pub mod seen;

use crate::git::{line, stdout};
use crate::review::{Branches, find_base};
use crate::worktree::{self, TaskRepo};
use seen::{Seen, SeenState};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// Merges looked at to find pull requests.
const MERGES_MAX: &str = "--max-count=300";
/// Merges into the default branch that tell the route.
const ROUTE_MERGES: usize = 40;
/// Names of base branches in any repository.
const BASES: [&str; 4] = ["test", "develop", "master", "main"];

/// A repository of the task.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct RepoPulls {
    pub name: String,
    pub path: PathBuf,
    /// `PROJECT/slug` of `origin`.
    pub origin: Option<String>,
    /// When `origin` was last fetched.
    pub fetched: Option<String>,
    pub branches: Vec<TaskBranch>,
    /// Worktree folders that are not on a branch.
    pub detached: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct TaskBranch {
    /// Names it in `targets`.
    pub id: String,
    pub name: String,
    /// The task's worktree it is checked out in.
    pub worktree: Option<TaskRepo>,
    /// The commit all of this is about.
    pub tip: String,
    /// The name on `origin`: the upstream's, or the one to suggest.
    pub remote: String,
    /// The user may still choose the name: nothing says where it belongs.
    pub renamable: bool,
    /// `origin` had it at the last fetch or push.
    pub published: bool,
    /// Commits `origin` does not have.
    #[ts(type = "number")]
    pub to_push: u64,
    /// Commits of the branch on `origin` that are not here.
    #[ts(type = "number")]
    pub behind: u64,
    /// Changed files that are not committed.
    #[ts(type = "number")]
    pub uncommitted: u64,
    pub push: PushState,
    /// Branches the first pull request can go to.
    pub targets: Vec<String>,
    pub steps: Vec<Step>,
}

/// Whether there is something to push.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PushState {
    /// A base branch: never pushed from here, so without steps.
    Base,
    NoOrigin,
    /// Commits, or only the branch: another one may have brought its commits.
    Ready,
    Nothing,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StepState {
    /// The target has the branch's commits.
    Done,
    /// There is a pull request, not merged as far as known.
    Open,
    /// A pull request can be opened.
    Ready,
    /// There are commits to push first.
    Unpushed,
    /// The step before is not done.
    Waiting,
    /// The branch has no commits the target does not have.
    Nothing,
}

/// One pull request on the way: `from` and `to` are branches of `origin`.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Step {
    pub from: String,
    pub to: String,
    pub state: StepState,
    pub pr: Option<PullRequest>,
    /// From the staging branch to the default one, with everyone's changes.
    pub promotion: bool,
    /// What an unfinished promotion brings.
    pub brings: Option<Brings>,
}

/// Commits, merges not counted.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Brings {
    #[ts(type = "number")]
    pub commits: u64,
    /// How many of them came from this branch.
    #[ts(type = "number")]
    pub own: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PullRequest {
    pub id: u32,
    pub url: Option<String>,
}

fn branch_id(repo: &Path, branch: &str) -> String {
    format!("{}\n{branch}", repo.display())
}

/// Every repository of the task. `targets`: where the user wants the first
/// pull request of a branch to go, by the branch's `id`.
pub fn read(
    repos: &[TaskRepo],
    key: &str,
    targets: &HashMap<String, String>,
    seen: &[Seen],
) -> Vec<RepoPulls> {
    let mut by_repo: BTreeMap<&Path, Vec<&TaskRepo>> = BTreeMap::new();
    for r in repos {
        by_repo.entry(&r.repo).or_default().push(r);
    }
    std::thread::scope(|s| {
        let all: Vec<_> = by_repo
            .into_iter()
            .map(|(repo, trees)| s.spawn(move || read_repo(repo, &trees, key, targets, seen)))
            .collect();
        all.into_iter()
            .map(|t| t.join().expect("does not panic"))
            .collect()
    })
}

/// A local branch as `for-each-ref` tells it.
struct Local {
    name: String,
    tip: String,
    /// Of `origin`, without the prefix.
    upstream: Option<String>,
}

fn local_branches(repo: &Path) -> Vec<Local> {
    let format = "--format=%(refname:lstrip=2)%1f%(objectname)%1f%(upstream)";
    line(repo, &["for-each-ref", format, "refs/heads"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\x1f');
            Some(Local {
                name: parts.next()?.to_string(),
                tip: parts.next()?.to_string(),
                upstream: parts
                    .next()?
                    .strip_prefix("refs/remotes/origin/")
                    .map(String::from),
            })
        })
        .collect()
}

/// Whether `name` has the task's key in it, not the beginning of another one.
fn names_task(name: &str, key: &str) -> bool {
    let (name, key) = (name.to_ascii_lowercase(), key.to_ascii_lowercase());
    name.match_indices(&key).any(|(at, _)| {
        let before = name[..at].chars().next_back();
        let after = name[at + key.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// A merge into a branch, as Bitbucket words it: `Pull request #N: …`, then
/// `Merge in PROJECT/slug from A to B`.
struct Merge {
    sha: String,
    id: Option<u32>,
    from: Option<String>,
}

fn parse_merge(record: &str) -> Option<Merge> {
    let (sha, message) = record.trim_start().split_once('\x1f')?;
    let id = message.strip_prefix("Pull request #").and_then(|rest| {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        rest[..digits].parse().ok()
    });
    let from = message
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Merge in ")?.split_once(" from "))
        .find_map(|(_, names)| Some(names.rsplit_once(" to ")?.0.to_string()));
    Some(Merge {
        sha: sha.to_string(),
        id,
        from,
    })
}

fn origin_ref(branch: &str) -> String {
    format!("refs/remotes/origin/{branch}")
}

/// The merges `origin/<branch>` is made of, newest first.
fn merges(repo: &Path, branch: &str) -> Vec<Merge> {
    let args = [
        "log",
        "--first-parent",
        "--merges",
        "--no-show-signature",
        "--no-color",
        MERGES_MAX,
        "--format=%H%x1f%B%x1e",
        &origin_ref(branch),
        "--",
    ];
    line(repo, &args)
        .unwrap_or_default()
        .split('\x1e')
        .filter_map(parse_merge)
        .collect()
}

/// `rev-list --count` of the arguments; `None` when git cannot tell.
fn count(repo: &Path, args: &[&str]) -> Option<u64> {
    let all: Vec<&str> = ["rev-list", "--count"]
        .iter()
        .chain(args)
        .copied()
        .collect();
    line(repo, &all)?.parse().ok()
}

/// The way of changes to the default branch.
struct Route {
    /// The default branch.
    main: Option<String>,
    /// The branch that changes are gathered in before they go to `main`.
    staging: Option<String>,
}

impl Route {
    /// With the merges into the default branch, which tell it.
    fn read(repo: &Path, all: &Branches) -> (Route, Vec<Merge>) {
        let main = worktree::default_branch_of(repo, |b| all.origin.contains(b));
        let merges = main.as_deref().map(|m| merges(repo, m)).unwrap_or_default();
        let staging = find_staging(&merges, all);
        (Route { main, staging }, merges)
    }

    /// Where work ends up: never pushed to from here.
    fn is_base(&self, branch: &str) -> bool {
        BASES.contains(&branch)
            || [&self.main, &self.staging]
                .into_iter()
                .flatten()
                .any(|b| b == branch)
    }
}

/// The branch more than half of the last merges into the default one are from.
fn find_staging(merges: &[Merge], all: &Branches) -> Option<String> {
    let mut times: HashMap<&str, usize> = HashMap::new();
    let mut total = 0;
    for from in merges
        .iter()
        .filter_map(|m| m.from.as_deref())
        .take(ROUTE_MERGES)
    {
        *times.entry(from).or_default() += 1;
        total += 1;
    }
    let (name, most) = times.into_iter().max_by_key(|(_, n)| *n)?;
    (most > 1 && most * 2 > total && all.origin.contains(name)).then(|| name.to_string())
}

/// What a remote's address says about a Bitbucket repository.
#[derive(Debug, PartialEq)]
struct Origin {
    host: String,
    project: String,
    slug: String,
}

impl Origin {
    /// `ssh://git@host:7999/project/slug.git`, `https://host/scm/project/slug.git`
    /// or `git@host:project/slug.git`.
    fn parse(url: &str) -> Option<Origin> {
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            None => url.split_once(':')?,
        };
        let host = host.rsplit('@').next()?.split(':').next()?;
        let path = path.trim_end_matches('/');
        let mut parts = path.strip_suffix(".git").unwrap_or(path).rsplit('/');
        let (slug, project) = (parts.next()?, parts.next()?);
        let fine = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c))
        };
        [host, project, slug]
            .iter()
            .all(|s| fine(s))
            .then(|| Origin {
                host: host.to_string(),
                project: project.to_string(),
                slug: slug.to_string(),
            })
    }

    fn pull_request(&self, id: u32) -> String {
        let Origin {
            host,
            project,
            slug,
        } = self;
        let owner = match project.strip_prefix('~') {
            Some(user) => format!("users/{user}"),
            None => format!("projects/{}", project.to_uppercase()),
        };
        format!("https://{host}/{owner}/repos/{slug}/pull-requests/{id}")
    }
}

/// When the repository or a worktree of it was last fetched.
fn fetched(repo: &Path) -> Option<String> {
    let git = repo.join(".git");
    let trees = std::fs::read_dir(git.join("worktrees"));
    let trees = trees.into_iter().flatten().flatten().map(|e| e.path());
    let last = std::iter::once(git)
        .chain(trees)
        .filter_map(|d| d.join("FETCH_HEAD").metadata().ok()?.modified().ok())
        .max()?;
    Some(chrono::DateTime::<chrono::Utc>::from(last).to_rfc3339())
}

/// What is known of one repository while its branches are read.
struct Reader<'a> {
    repo: &'a Path,
    all: Branches,
    route: Route,
    has_origin: bool,
    /// When its address is one of Bitbucket.
    origin: Option<Origin>,
    /// Pull requests of this repository told in chats.
    seen: Vec<&'a Seen>,
    merges: HashMap<String, Vec<Merge>>,
}

fn read_repo(
    repo: &Path,
    trees: &[&TaskRepo],
    key: &str,
    targets: &HashMap<String, String>,
    seen: &[Seen],
) -> RepoPulls {
    let all = Branches::read(repo);
    let (route, into_main) = Route::read(repo, &all);
    let merges = route.main.iter().cloned().zip([into_main]).collect();
    let url = line(repo, &["remote", "get-url", "origin"]);
    let origin = url.as_deref().and_then(Origin::parse);
    let is_here = |s: &&Seen| {
        origin.as_ref().is_some_and(|o| {
            o.slug.eq_ignore_ascii_case(&s.slug) && o.project.eq_ignore_ascii_case(&s.project)
        })
    };
    let mut reader = Reader {
        repo,
        all,
        seen: seen.iter().filter(is_here).collect(),
        route,
        has_origin: url.is_some(),
        origin,
        merges,
    };

    let mut checked_out: HashMap<String, &TaskRepo> = HashMap::new();
    let mut detached = Vec::new();
    for tree in trees {
        match line(&tree.path, &["symbolic-ref", "--short", "-q", "HEAD"]) {
            Some(branch) => drop(checked_out.insert(branch, tree)),
            None => detached.push(tree.dir.clone()),
        }
    }
    let mut branches = Vec::new();
    for l in local_branches(repo) {
        let tree = checked_out.get(&l.name).copied();
        if tree.is_some() || (names_task(&l.name, key) && !reader.route.is_base(&l.name)) {
            branches.push(reader.branch(&l, tree, targets));
        }
    }
    branches.sort_by_key(|b| b.worktree.is_none());
    RepoPulls {
        name: repo
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: repo.to_path_buf(),
        origin: reader
            .origin
            .map(|o| format!("{}/{}", o.project.to_uppercase(), o.slug)),
        fetched: fetched(repo),
        branches,
        detached,
    }
}

impl Reader<'_> {
    /// The name a branch gets on `origin`, and whether the user may change it.
    fn remote_name(&self, local: &Local) -> (String, bool) {
        if let Some(up) = local.upstream.as_ref().filter(|u| !self.route.is_base(u)) {
            return (up.clone(), false);
        }
        let name = &local.name;
        let known = self.all.origin.contains(name);
        if known || name.contains('/') {
            return (name.clone(), !known);
        }
        (format!("feature/{name}"), true)
    }

    fn branch(
        &mut self,
        local: &Local,
        tree: Option<&TaskRepo>,
        targets: &HashMap<String, String>,
    ) -> TaskBranch {
        let (remote, renamable) = self.remote_name(local);
        let published = self.all.origin.contains(&remote);
        let tip = local.tip.as_str();
        let (to_push, behind) = if published {
            self.apart(tip, &origin_ref(&remote))
        } else {
            let new = count(self.repo, &[tip, "--not", "--remotes=origin"]);
            (new.unwrap_or(0), 0)
        };
        let push = if self.route.is_base(&local.name) {
            PushState::Base
        } else if !self.has_origin {
            PushState::NoOrigin
        } else if to_push > 0 {
            PushState::Ready
        } else {
            PushState::Nothing
        };
        let mut out = TaskBranch {
            id: branch_id(self.repo, &local.name),
            name: local.name.clone(),
            worktree: tree.cloned(),
            tip: local.tip.clone(),
            remote,
            renamable,
            published,
            to_push,
            behind,
            uncommitted: tree.map_or(0, |t| uncommitted(&t.path)),
            push,
            targets: Vec::new(),
            steps: Vec::new(),
        };
        if matches!(push, PushState::Base | PushState::NoOrigin) {
            return out;
        }
        let made_from = find_base(self.repo, &local.name, &self.all);
        out.targets = self.targets(made_from.as_deref(), &out.remote);
        let first = targets
            .get(&out.id)
            .filter(|t| out.targets.contains(t))
            .cloned()
            .or_else(|| self.first_target(made_from));
        let Some(first) = first else { return out };
        let step = self.first_step(&out, first);
        let promotion = (self.route.staging.as_ref() == Some(&step.to))
            .then(|| self.promotion(&out, &step))
            .flatten();
        if step.state == StepState::Unpushed {
            out.push = PushState::Ready;
        }
        out.steps.push(step);
        out.steps.extend(promotion);
        out
    }

    /// How many commits only `tip` has, and how many only `other`.
    fn apart(&self, tip: &str, other: &str) -> (u64, u64) {
        let range = format!("{tip}...{other}");
        let args = ["rev-list", "--count", "--left-right", &range];
        let both = line(self.repo, &args).unwrap_or_default();
        let mut counts = both.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (counts.next().unwrap_or(0), counts.next().unwrap_or(0))
    }

    /// Where the branch's pull request goes unless the user says otherwise.
    fn first_target(&self, made_from: Option<String>) -> Option<String> {
        self.route
            .staging
            .clone()
            .or_else(|| made_from.filter(|b| self.route.is_base(b) && self.all.origin.contains(b)))
            .or_else(|| self.route.main.clone())
    }

    fn targets(&self, made_from: Option<&str>, remote: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let route = [&self.route.staging, &self.route.main];
        let route = route.into_iter().flatten().map(String::as_str);
        for name in route.chain(made_from).chain(BASES) {
            if name != remote && self.all.origin.contains(name) && !out.iter().any(|o| o == name) {
                out.push(name.to_string());
            }
        }
        out
    }

    fn merges(&mut self, branch: &str) -> &[Merge] {
        let repo = self.repo;
        self.merges
            .entry(branch.to_string())
            .or_insert_with(|| merges(repo, branch))
    }

    fn pr(&self, id: u32) -> PullRequest {
        PullRequest {
            id,
            url: self.origin.as_ref().map(|o| o.pull_request(id)),
        }
    }

    /// The pull request of a chat's answer that is not known to be over. One
    /// told as merged stays until the merge is fetched.
    fn open(&mut self, from: &str, to: &str) -> Option<u32> {
        let seen = self
            .seen
            .iter()
            .filter(|s| s.from == from && s.to == to)
            .max_by_key(|s| s.id)
            .filter(|s| s.state != SeenState::Declined)?
            .id;
        let merged = self.merges(to).iter().any(|m| m.id == Some(seen));
        (!merged).then_some(seen)
    }

    /// Commits `tip` has and none of `targets` on `origin` does. Merges are not
    /// counted: a promotion leaves one in `master` that `test` never gets.
    fn missing(&self, tip: &str, targets: &[&str]) -> Option<u64> {
        let targets: Vec<String> = targets.iter().map(|t| origin_ref(t)).collect();
        let mut args = vec!["--no-merges", tip, "--not"];
        args.extend(targets.iter().map(String::as_str));
        count(self.repo, &args)
    }

    /// Whether `tip` has nothing but what the default branch and `to` have.
    fn only_main(&self, tip: &str, to: &str) -> bool {
        let main = self.route.main.as_deref();
        main.is_some_and(|main| main != to && self.missing(tip, &[main, to]) == Some(0))
    }

    /// The branch's own pull request.
    fn first_step(&mut self, b: &TaskBranch, to: String) -> Step {
        let missing = self.missing(&b.tip, &[&to]);
        let open = self.open(&b.remote, &to);
        let merged = self
            .merges(&to)
            .iter()
            .find(|m| m.from.as_deref() == Some(&b.remote))
            .and_then(|m| m.id)
            .or_else(|| {
                self.seen
                    .iter()
                    .filter(|s| s.from == b.remote && s.to == to && s.state == SeenState::Merged)
                    .map(|s| s.id)
                    .max()
            });
        let (state, pr) = match missing {
            Some(0) => match merged.or(open) {
                Some(id) => (StepState::Done, Some(id)),
                None => (StepState::Nothing, None),
            },
            // Just made from `main`, which may have commits that `to` lacks.
            _ if merged.is_none() && !b.published && self.only_main(&b.tip, &to) => {
                (StepState::Nothing, None)
            }
            _ if open.is_some() => (StepState::Open, open),
            _ if !b.published || b.to_push > 0 => (StepState::Unpushed, None),
            _ => (StepState::Ready, None),
        };
        Step {
            from: b.remote.clone(),
            to,
            state,
            pr: pr.map(|id| self.pr(id)),
            promotion: false,
            brings: None,
        }
    }

    /// The pull request from the staging branch to the default one, which
    /// brings everyone's changes.
    fn promotion(&mut self, b: &TaskBranch, first: &Step) -> Option<Step> {
        let main = self.route.main.clone()?;
        let staging = &first.to;
        let step = |state, pr| Step {
            from: staging.clone(),
            to: main.clone(),
            state,
            pr,
            promotion: true,
            brings: None,
        };
        if first.state != StepState::Done {
            return Some(step(StepState::Waiting, None));
        }
        if self.missing(&b.tip, &[&main]) == Some(0) {
            let pr = self.brought_by(&b.tip, &main).map(|id| self.pr(id));
            return Some(step(StepState::Done, pr));
        }
        let open = self.open(staging, &main).map(|id| self.pr(id));
        let state = match open {
            Some(_) => StepState::Open,
            None => StepState::Ready,
        };
        let brings = Brings {
            commits: self.missing(&origin_ref(staging), &[&main]).unwrap_or(0),
            own: self.own_commits(&b.remote, staging, &main),
        };
        Some(Step {
            brings: Some(brings),
            ..step(state, open)
        })
    }

    /// Commits that merges of `from` brought to `staging` and `main` lacks.
    fn own_commits(&mut self, from: &str, staging: &str, main: &str) -> u64 {
        let brought: Vec<String> = self
            .merges(staging)
            .iter()
            .filter(|m| m.from.as_deref() == Some(from))
            .map(|m| m.sha.clone())
            .collect();
        let main = origin_ref(main);
        brought
            .iter()
            .filter_map(|m| {
                let (theirs, before) = (format!("{m}^2"), format!("{m}^1"));
                count(
                    self.repo,
                    &["--no-merges", &theirs, "--not", &before, &main],
                )
            })
            .sum()
    }

    /// The pull request that brought `tip` to `branch`.
    fn brought_by(&mut self, tip: &str, branch: &str) -> Option<u32> {
        let range = format!("{tip}..{}", origin_ref(branch));
        let after = line(self.repo, &["rev-list", "--ancestry-path", &range])?;
        let after: HashSet<&str> = after.lines().collect();
        self.merges(branch)
            .iter()
            .rfind(|m| after.contains(m.sha.as_str()))?
            .id
    }
}

/// How many files `git status` lists. The index is not refreshed.
fn uncommitted(worktree: &Path) -> u64 {
    stdout(worktree, &["status", "--porcelain"])
        .map_or(0, |o| o.iter().filter(|b| **b == b'\n').count() as u64)
}

#[cfg(test)]
mod tests;
