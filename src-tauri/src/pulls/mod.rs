//! How far a task's branches have got: what is to be pushed, and the pull
//! requests on the way to the default branch. Whether commits are in a branch is
//! told by git, from what the last fetch brought. Pull requests come from
//! Bitbucket as last asked: they tell the open ones, and the merges git does not
//! recognize.

pub mod draft;
pub mod push;

use crate::bitbucket::{Pr, PrState, Site, repo_id};
use crate::git::{git, line, stdout};
use crate::review::{Branches, created_from, find_base};
use crate::worktree::{self, TaskRepo};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
    pub hosting: Hosting,
    /// When `origin` was last fetched, if that can be told.
    pub fetched: Option<String>,
    /// Git failed: nothing below is known.
    pub error: Option<String>,
    pub branches: Vec<TaskBranch>,
    /// Worktree folders that are not on a branch.
    pub detached: Vec<String>,
}

/// Whether pull requests of the repository can be seen and created.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Hosting {
    Ready,
    /// There is no connection to Bitbucket.
    NotConnected,
    /// `origin` is not on the server jirmux is connected to.
    Elsewhere,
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
    /// The target has the branch's commits, or a merged pull request took all
    /// of them.
    Done,
    /// There is a pull request, not merged as far as known.
    Open,
    /// A pull request can be opened.
    Ready,
    /// There are commits to push first.
    Unpushed,
    /// The step before is not done, or the commit its merge made is not known
    /// here: not fetched yet, or not named by Bitbucket.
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
    site: Option<&Site>,
) -> Vec<RepoPulls> {
    std::thread::scope(|s| {
        let all: Vec<_> = by_repo(repos)
            .into_iter()
            .map(|(repo, trees)| s.spawn(move || read_repo(repo, &trees, key, targets, site)))
            .collect();
        all.into_iter()
            .map(|t| t.join().expect("does not panic"))
            .collect()
    })
}

/// Git's answer. Unlike `line`, a failure is one: it must not look like a
/// branch with nothing to push.
fn ask(repo: &Path, args: &[&str]) -> Result<String, String> {
    let text = String::from_utf8_lossy(&stdout(repo, args)?)
        .trim()
        .to_string();
    Ok(text)
}

/// A local branch as `for-each-ref` tells it.
struct Local {
    name: String,
    tip: String,
    /// Of `origin`, without the prefix.
    upstream: Option<String>,
}

fn read_branches(repo: &Path) -> Result<(Vec<Local>, Branches), String> {
    const ORIGIN: &str = "refs/remotes/origin/";
    let format = "--format=%(refname)%1f%(objectname)%1f%(upstream)";
    let refs = ask(repo, &["for-each-ref", format, "refs/heads", ORIGIN])?;
    let mut local = Vec::new();
    let mut origin = HashSet::new();
    for l in refs.lines() {
        let parts: Vec<&str> = l.split('\x1f').collect();
        let [name, tip, upstream] = parts[..] else {
            return Err(format!("Unexpected answer of git for-each-ref: {l}"));
        };
        if let Some(name) = name.strip_prefix(ORIGIN) {
            if name != "HEAD" {
                origin.insert(name.to_string());
            }
        } else if let Some(name) = name.strip_prefix("refs/heads/") {
            local.push(Local {
                name: name.to_string(),
                tip: tip.to_string(),
                upstream: upstream.strip_prefix(ORIGIN).map(String::from),
            });
        }
    }
    let all = Branches {
        local: local.iter().map(|l| l.name.clone()).collect(),
        origin,
    };
    Ok((local, all))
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

/// A merge into a branch. Bitbucket words it `Pull request #N: …`, then
/// `Merge in PROJECT/slug from A to B`; git `Merge branch 'A' into B` or
/// `Merge remote-tracking branch 'origin/A' into B`.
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
        .find_map(|(_, names)| Some(names.rsplit_once(" to ")?.0))
        .or_else(|| {
            let quoted = message
                .strip_prefix("Merge branch '")
                .or_else(|| message.strip_prefix("Merge remote-tracking branch 'origin/"))?;
            Some(quoted.split_once('\'')?.0)
        })
        .map(String::from);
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
fn merges(repo: &Path, branch: &str) -> Result<Vec<Merge>, String> {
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
    let log = ask(repo, &args)?;
    Ok(log.split('\x1e').filter_map(parse_merge).collect())
}

/// `rev-list --count` of the arguments.
fn count(repo: &Path, args: &[&str]) -> Result<u64, String> {
    let all: Vec<&str> = ["rev-list", "--count"]
        .iter()
        .chain(args)
        .copied()
        .collect();
    number(&ask(repo, &all)?)
}

fn number(said: &str) -> Result<u64, String> {
    said.parse()
        .map_err(|_| format!("Unexpected answer of git rev-list: {said}"))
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
    fn read(repo: &Path, all: &Branches) -> Result<(Route, Vec<Merge>), String> {
        let main = worktree::default_branch_of(repo, |b| all.origin.contains(b));
        let Some(main) = main else {
            let staging = None;
            return Ok((Route { main, staging }, Vec::new()));
        };
        let merges = merges(repo, &main)?;
        let staging = find_staging(&merges, &main, all);
        let main = Some(main);
        Ok((Route { main, staging }, merges))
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

/// The branch more than half of the last merges into `main` are from. A name
/// not known for it needs some more of them: a task's branch may be merged
/// twice.
fn find_staging(merges: &[Merge], main: &str, all: &Branches) -> Option<String> {
    let mut times: HashMap<&str, usize> = HashMap::new();
    let mut total = 0;
    for from in merges
        .iter()
        .filter_map(|m| m.from.as_deref())
        .filter(|from| *from != main)
        .take(ROUTE_MERGES)
    {
        *times.entry(from).or_default() += 1;
        total += 1;
    }
    let (name, most) = times.into_iter().max_by_key(|(_, n)| *n)?;
    let enough = if BASES.contains(&name) { 2 } else { 5 };
    (most >= enough && most * 2 > total && all.origin.contains(name)).then(|| name.to_string())
}

/// What a remote's address says about a Bitbucket repository.
#[derive(Debug, PartialEq)]
pub struct Origin {
    pub host: String,
    pub project: String,
    pub slug: String,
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

    /// `base`: the server's address when it is known better than from git's.
    fn pull_request(&self, base: Option<&str>, id: u32) -> String {
        let Origin {
            host,
            project,
            slug,
        } = self;
        let base = base.map_or_else(|| format!("https://{host}"), String::from);
        let owner = match project.strip_prefix('~') {
            Some(user) => format!("users/{user}"),
            None => format!("projects/{}", project.to_uppercase()),
        };
        format!("{base}/{owner}/repos/{slug}/pull-requests/{id}")
    }
}

/// Where `origin` of the repository is, if on a Bitbucket.
pub fn origin_of(repo: &Path) -> Option<Origin> {
    Origin::parse(&line(repo, &["remote", "get-url", "origin"])?)
}

/// When the branches of the route were last fetched, by the repository or a
/// worktree of it. A fetch that fails leaves `FETCH_HEAD` empty, and one of a
/// single branch names only that.
fn fetched(repo: &Path, route: &Route) -> Option<DateTime<Utc>> {
    let git = repo.join(".git");
    let trees = std::fs::read_dir(git.join("worktrees"));
    let trees = trees.into_iter().flatten().flatten().map(|e| e.path());
    let main = route.main.as_ref()?;
    let needed: Vec<String> = [Some(main), route.staging.as_ref()]
        .into_iter()
        .flatten()
        .map(|b| format!("branch '{b}' of "))
        .collect();
    let last = std::iter::once(git)
        .chain(trees)
        .map(|d| d.join("FETCH_HEAD"))
        .filter(|f| {
            std::fs::read_to_string(f).is_ok_and(|text| needed.iter().all(|n| text.contains(n)))
        })
        .filter_map(|f| f.metadata().ok()?.modified().ok())
        .max()?;
    Some(last.into())
}

/// The branch checked out in a worktree; `None` when it is on none.
fn branch_of(worktree: &Path) -> Result<Option<String>, String> {
    let out = git(worktree, &["symbolic-ref", "--short", "-q", "HEAD"])?;
    match out.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )),
        Some(1) => Ok(None),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// The task's worktree of `repo` that `branch` is checked out in.
pub fn worktree_of<'a>(
    trees: &'a [TaskRepo],
    repo: &Path,
    branch: &str,
) -> Result<Option<&'a Path>, String> {
    for tree in trees.iter().filter(|t| t.repo == repo) {
        if branch_of(&tree.path)?.as_deref() == Some(branch) {
            return Ok(Some(&tree.path));
        }
    }
    Ok(None)
}

impl Merge {
    /// In a terminal the local branch may be merged, by its own name.
    fn is_of(&self, b: &TaskBranch) -> bool {
        self.from
            .as_ref()
            .is_some_and(|f| *f == b.remote || *f == b.name)
    }
}

/// What is known of one repository while its branches are read.
struct Reader<'a> {
    repo: &'a Path,
    all: Branches,
    route: Route,
    fetched: Option<DateTime<Utc>>,
    hosting: Hosting,
    has_origin: bool,
    /// When its address is one of Bitbucket.
    origin: Option<Origin>,
    /// Where its pages are, when jirmux is connected to it.
    web: Option<String>,
    /// Pull requests of this repository, as last told.
    prs: Vec<&'a Pr>,
    merges: HashMap<String, Vec<Merge>>,
}

fn read_repo(
    repo: &Path,
    trees: &[&TaskRepo],
    key: &str,
    targets: &HashMap<String, String>,
    site: Option<&Site>,
) -> RepoPulls {
    let mut out = RepoPulls {
        name: repo
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: repo.to_path_buf(),
        origin: None,
        hosting: Hosting::NotConnected,
        fetched: None,
        error: None,
        branches: Vec::new(),
        detached: Vec::new(),
    };
    if let Err(e) = fill(&mut out, trees, key, targets, site) {
        out.branches.clear();
        out.detached.clear();
        out.error = Some(e);
    }
    out
}

fn fill(
    out: &mut RepoPulls,
    trees: &[&TaskRepo],
    key: &str,
    targets: &HashMap<String, String>,
    site: Option<&Site>,
) -> Result<(), String> {
    let path = out.path.clone();
    let (mut reader, local) = Reader::new(&path, site)?;
    out.hosting = reader.hosting;
    out.fetched = reader.fetched.map(|t| t.to_rfc3339());
    out.origin = reader
        .origin
        .as_ref()
        .map(|o| format!("{}/{}", o.project.to_uppercase(), o.slug));
    let (branches, detached) = reader.of_task(local, trees, key)?;
    out.detached = detached;
    for (local, tree) in branches {
        out.branches.push(reader.branch(&local, tree, targets)?);
    }
    out.branches.sort_by_key(|b| b.worktree.is_none());
    Ok(())
}

fn by_repo(repos: &[TaskRepo]) -> BTreeMap<&Path, Vec<&TaskRepo>> {
    let mut out: BTreeMap<&Path, Vec<&TaskRepo>> = BTreeMap::new();
    for r in repos {
        out.entry(&r.repo).or_default().push(r);
    }
    out
}

/// How far the server's clock may be from this one, and how long a fetch takes.
const CLOCKS_APART: chrono::Duration = chrono::Duration::minutes(10);

/// Whose pull requests matter to a task, in one repository.
pub struct Sources {
    pub path: PathBuf,
    pub origin: Origin,
    /// The task's branches, as `origin` calls them.
    pub branches: BTreeSet<String>,
    pub staging: Option<String>,
}

/// Of the repositories on `site`. One git fails in is left out: `read` tells.
pub fn sources(repos: &[TaskRepo], key: &str, site: &Site) -> Vec<Sources> {
    let of = |repo: &Path, trees: &[&TaskRepo]| {
        let (reader, local) = Reader::new(repo, Some(site)).ok()?;
        if reader.hosting != Hosting::Ready {
            return None;
        }
        let (local, _) = reader.of_task(local, trees, key).ok()?;
        let own = local.iter().filter(|(l, _)| !reader.route.is_base(&l.name));
        let names = own.map(|(l, _)| Ok(reader.remote_name(l)?.0));
        Some(Sources {
            path: repo.to_path_buf(),
            branches: names.collect::<Result<_, String>>().ok()?,
            staging: reader.route.staging,
            origin: reader.origin?,
        })
    };
    let all = by_repo(repos);
    all.iter()
        .filter_map(|(repo, trees)| of(repo, trees))
        .collect()
}

/// A merged pull request that took all of a branch, though git does not find
/// the branch's commits in the target: a squash, or a merge not fetched yet.
struct Landed<'a> {
    id: u32,
    /// The commit that stands for the branch in the target, if it is here and
    /// Bitbucket names it.
    made: Option<&'a str>,
}

impl<'a> Reader<'a> {
    fn new(repo: &'a Path, site: Option<&'a Site>) -> Result<(Reader<'a>, Vec<Local>), String> {
        let (local, all) = read_branches(repo)?;
        let (route, into_main) = Route::read(repo, &all)?;
        let url = line(repo, &["remote", "get-url", "origin"]);
        let origin = url.as_deref().and_then(Origin::parse);
        let here = |site: &&Site| origin.as_ref().is_some_and(|o| site.is_at(&o.host));
        let hosting = match site {
            None => Hosting::NotConnected,
            Some(site) if here(&site) => Hosting::Ready,
            Some(_) => Hosting::Elsewhere,
        };
        let site = site.filter(here);
        let id = origin.as_ref().map(|o| repo_id(&o.project, &o.slug));
        let prs = site.map(|s| s.prs.as_slice()).unwrap_or_default();
        let reader = Reader {
            repo,
            all,
            hosting,
            fetched: fetched(repo, &route),
            prs: prs
                .iter()
                .filter(|p| Some(&p.repo) == id.as_ref())
                .collect(),
            web: site.map(|s| s.base.clone()),
            merges: route.main.iter().cloned().zip([into_main]).collect(),
            route,
            has_origin: url.is_some(),
            origin,
        };
        Ok((reader, local))
    }

    /// The branches of the task, and its worktrees on none.
    #[allow(clippy::type_complexity)]
    fn of_task<'t>(
        &self,
        local: Vec<Local>,
        trees: &[&'t TaskRepo],
        key: &str,
    ) -> Result<(Vec<(Local, Option<&'t TaskRepo>)>, Vec<String>), String> {
        let mut checked_out: HashMap<String, &TaskRepo> = HashMap::new();
        let mut detached = Vec::new();
        for tree in trees {
            match branch_of(&tree.path)? {
                Some(branch) => drop(checked_out.insert(branch, tree)),
                None => detached.push(tree.dir.clone()),
            }
        }
        let branches = local.into_iter().filter_map(|l| {
            let tree = checked_out.get(&l.name).copied();
            let named = names_task(&l.name, key) && !self.route.is_base(&l.name);
            (tree.is_some() || named).then_some((l, tree))
        });
        Ok((branches.collect(), detached))
    }

    /// The name a branch gets on `origin`, and whether the user may change it.
    fn remote_name(&self, local: &Local) -> Result<(String, bool), String> {
        let name = &local.name;
        if let Some(up) = &local.upstream
            && self.is_own(name, up)?
        {
            return Ok((up.clone(), false));
        }
        let known = self.all.origin.contains(name);
        if known || name.contains('/') {
            return Ok((name.clone(), !known));
        }
        Ok((format!("feature/{name}"), true))
    }

    /// Whether the upstream is where the branch goes. After `git checkout -b X
    /// origin/Y` it is where the branch came from: a push there would land on
    /// somebody else's branch. When the reflog does not tell, it is not trusted.
    fn is_own(&self, name: &str, upstream: &str) -> Result<bool, String> {
        // `K-1`, `feature/K-1` and `bugfix/K-1` are one branch.
        let last = |name: &str| name.rsplit('/').next().map(String::from);
        if self.route.is_base(upstream) {
            return Ok(false);
        }
        if last(name) == last(upstream) {
            return Ok(true);
        }
        let from = created_from(self.repo, name)?;
        Ok(from.is_some_and(|from| last(&from) != last(upstream)))
    }

    fn branch(
        &mut self,
        local: &Local,
        tree: Option<&TaskRepo>,
        targets: &HashMap<String, String>,
    ) -> Result<TaskBranch, String> {
        let (remote, renamable) = self.remote_name(local)?;
        let published = self.all.origin.contains(&remote);
        let tip = local.tip.as_str();
        let (to_push, behind) = if published {
            self.apart(tip, &origin_ref(&remote))?
        } else {
            let new = count(self.repo, &[tip, "--not", "--remotes=origin"])?;
            (new, 0)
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
            uncommitted: match tree {
                Some(t) => uncommitted(&t.path)?,
                None => 0,
            },
            push,
            targets: Vec::new(),
            steps: Vec::new(),
        };
        if matches!(push, PushState::Base | PushState::NoOrigin) {
            return Ok(out);
        }
        let made_from = find_base(self.repo, &local.name, &self.all);
        out.targets = self.targets(made_from.as_deref(), &out.remote);
        let first = targets
            .get(&out.id)
            .filter(|t| out.targets.contains(t))
            .cloned()
            .or_else(|| self.first_target(made_from));
        let Some(first) = first else {
            return Ok(out);
        };
        let is_in = self.is_all_in(&out, &first)?;
        let landed = if is_in {
            None
        } else {
            self.landed(&out, &first)?
        };
        if landed.is_some() && !published {
            // Merged and deleted there: a push would only bring it back.
            (out.push, out.to_push) = (PushState::Nothing, 0);
        }
        let step = self.first_step(&out, first, is_in, landed.as_ref())?;
        let promotion = match self.route.main.clone() {
            Some(main) if self.route.staging.as_ref() == Some(&step.to) => {
                Some(self.promotion(&out, &step, landed.as_ref(), main)?)
            }
            _ => None,
        };
        if step.state == StepState::Unpushed {
            out.push = PushState::Ready;
        }
        out.steps.push(step);
        out.steps.extend(promotion);
        Ok(out)
    }

    /// How many commits only `tip` has, and how many only `other`.
    fn apart(&self, tip: &str, other: &str) -> Result<(u64, u64), String> {
        let range = format!("{tip}...{other}");
        let both = ask(self.repo, &["rev-list", "--count", "--left-right", &range])?;
        let (mine, theirs) = both.split_once('\t').unwrap_or((&both, ""));
        Ok((number(mine)?, number(theirs)?))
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

    fn merges(&mut self, branch: &str) -> Result<&[Merge], String> {
        if !self.merges.contains_key(branch) {
            let read = merges(self.repo, branch)?;
            self.merges.insert(branch.to_string(), read);
        }
        Ok(&self.merges[branch])
    }

    fn pr(&self, id: u32) -> PullRequest {
        PullRequest {
            id,
            url: self
                .origin
                .as_ref()
                .map(|o| o.pull_request(self.web.as_deref(), id)),
        }
    }

    fn prs_of(
        &self,
        from: &str,
        to: &str,
        state: PrState,
    ) -> impl Iterator<Item = &'a Pr> + use<'_, 'a> {
        let all = self.prs.iter().copied();
        let (from, to) = (from.to_string(), to.to_string());
        all.filter(move |p| p.from == from && p.to == to && p.state == state)
    }

    /// The open pull request, unless a later fetch brought its merge.
    fn open(&mut self, from: &str, to: &str) -> Result<Option<u32>, String> {
        let open = self.prs_of(from, to, PrState::Open).map(|p| p.id).max();
        let Some(id) = open else { return Ok(None) };
        let merged = self.merges(to)?.iter().any(|m| m.id == Some(id));
        Ok((!merged).then_some(id))
    }

    fn landed(&self, b: &TaskBranch, to: &str) -> Result<Option<Landed<'a>>, String> {
        let merged: Vec<&Pr> = self.prs_of(&b.remote, to, PrState::Merged).collect();
        let theirs = origin_ref(&b.remote);
        let mut left = vec!["--ignore-missing", &b.tip];
        if b.published && b.behind > 0 {
            left.push(&theirs);
        }
        left.push("--not");
        let took_all = |by: &[&Pr]| {
            let tips = by.iter().filter_map(|p| p.tip.as_deref());
            Ok::<_, String>(
                count(self.repo, &[&left[..], &tips.collect::<Vec<_>>()].concat())? == 0,
            )
        };
        // Work went on after the last one: no need to look at each.
        if merged.is_empty() || !took_all(&merged)? {
            return Ok(None);
        }
        for pr in merged {
            let made = pr.merge.as_deref().filter(|m| self.has(m));
            // A target made anew may have lost it. One that is not here was
            // merged after the last fetch, or was lost before it.
            let there = match (made, &pr.merge) {
                (Some(made), _) => self.missing(made, &[to], &[])? == 0,
                (None, Some(_)) => pr.closed.is_some_and(|merged| {
                    let since = merged + CLOCKS_APART;
                    self.fetched.is_none_or(|last| last < since)
                }),
                // Bitbucket names none: nothing to look for.
                (None, None) => true,
            };
            if there && took_all(&[pr])? {
                return Ok(Some(Landed { id: pr.id, made }));
            }
        }
        Ok(None)
    }

    /// Whether the commit is in the repository.
    fn has(&self, commit: &str) -> bool {
        let commit = format!("{commit}^{{commit}}");
        line(self.repo, &["rev-parse", "--verify", "--quiet", &commit]).is_some()
    }

    /// Commits of `kind` that `tip` has and none of `targets` on `origin` does.
    fn missing(&self, tip: &str, targets: &[&str], kind: &[&str]) -> Result<u64, String> {
        let targets: Vec<String> = targets.iter().map(|t| origin_ref(t)).collect();
        let mut args = kind.to_vec();
        args.extend([tip, "--not"]);
        args.extend(targets.iter().map(String::as_str));
        count(self.repo, &args)
    }

    /// Whether `to` has all of `tip`. A promotion leaves a merge in the default
    /// branch that the staging one never gets: only those may be missing.
    fn is_in(&self, tip: &str, to: &str) -> Result<bool, String> {
        let mut known = vec![to];
        known.extend(self.route.main.as_deref());
        Ok(self.missing(tip, &[to], &["--no-merges"])? == 0
            && self.missing(tip, &known, &["--merges"])? == 0)
    }

    /// Whether `to` has all of the branch: what is here, and what `origin` has
    /// of it beyond that.
    fn is_all_in(&self, b: &TaskBranch, to: &str) -> Result<bool, String> {
        Ok(self.is_in(&b.tip, to)?
            && (!b.published || b.behind == 0 || self.is_in(&origin_ref(&b.remote), to)?))
    }

    /// Whether `tip` has nothing but what the default branch and `to` have.
    fn is_fresh(&self, tip: &str, to: &str) -> Result<bool, String> {
        match self.route.main.as_deref() {
            Some(main) => Ok(self.missing(tip, &[main, to], &[])? == 0),
            None => Ok(false),
        }
    }

    /// The branch's own pull request.
    fn first_step(
        &mut self,
        b: &TaskBranch,
        to: String,
        is_in: bool,
        landed: Option<&Landed>,
    ) -> Result<Step, String> {
        let open = self.open(&b.remote, &to)?;
        // The merge, and its pull request when that is known.
        let merged = self
            .merges(&to)?
            .iter()
            .find(|m| m.is_of(b))
            .map(|m| m.id)
            .or_else(|| {
                let merged = self.prs_of(&b.remote, &to, PrState::Merged);
                merged.map(|p| Some(p.id)).max()
            });
        let (state, pr) = if is_in {
            match merged.or(open.map(Some)) {
                Some(id) => (StepState::Done, id),
                None => (StepState::Nothing, None),
            }
        } else if let Some(landed) = landed {
            (StepState::Done, Some(landed.id))
        } else if merged.is_none() && !b.published && self.is_fresh(&b.tip, &to)? {
            // Just made from the default branch, which may be ahead of `to`.
            (StepState::Nothing, None)
        } else if !b.published {
            // The branch may be gone from `origin` with its pull request.
            (StepState::Unpushed, open)
        } else if open.is_some() {
            (StepState::Open, open)
        } else if b.to_push > 0 {
            (StepState::Unpushed, None)
        } else {
            (StepState::Ready, None)
        };
        Ok(Step {
            from: b.remote.clone(),
            to,
            state,
            pr: pr.map(|id| self.pr(id)),
            promotion: false,
            brings: None,
        })
    }

    /// The pull request from the staging branch to the default one, which
    /// brings everyone's changes.
    fn promotion(
        &mut self,
        b: &TaskBranch,
        first: &Step,
        landed: Option<&Landed>,
        main: String,
    ) -> Result<Step, String> {
        let staging = &first.to;
        let step = |state, pr, brings| Step {
            from: staging.clone(),
            to: main.clone(),
            state,
            pr,
            promotion: true,
            brings,
        };
        if first.state != StepState::Done {
            return Ok(step(StepState::Waiting, None, None));
        }
        let made = match landed {
            // Without the commit nobody can tell how far it got.
            Some(Landed { made: None, .. }) => return Ok(step(StepState::Waiting, None, None)),
            Some(landed) => landed.made,
            None => None,
        };
        let is_in = match made {
            Some(made) => self.missing(made, &[&main], &[])? == 0,
            None => self.is_all_in(b, &main)?,
        };
        if is_in {
            let pr = self.brought_by(made.unwrap_or(&b.tip), &main)?;
            return Ok(step(StepState::Done, pr.map(|id| self.pr(id)), None));
        }
        let brings = Brings {
            commits: self.missing(&origin_ref(staging), &[&main], &["--no-merges"])?,
            // A squash leaves nothing git could count by.
            own: match made {
                Some(_) => self.own_commits(b, staging, &main)?.max(1),
                None => self.own_commits(b, staging, &main)?,
            },
        };
        let open = self.open(staging, &main)?.map(|id| self.pr(id));
        let state = match open {
            Some(_) => StepState::Open,
            None => StepState::Ready,
        };
        Ok(step(state, open, Some(brings)))
    }

    /// Commits that merges of the branch brought to `staging` and `main` lacks.
    fn own_commits(&mut self, b: &TaskBranch, staging: &str, main: &str) -> Result<u64, String> {
        let brought: Vec<String> = self
            .merges(staging)?
            .iter()
            .filter(|m| m.is_of(b))
            .map(|m| m.sha.clone())
            .collect();
        let main = origin_ref(main);
        let mut own = 0;
        for m in brought {
            let (theirs, before) = (format!("{m}^2"), format!("{m}^1"));
            let args = ["--no-merges", &theirs, "--not", &before, &main];
            own += count(self.repo, &args)?;
        }
        Ok(own)
    }

    /// The pull request that brought `tip` to `branch`.
    fn brought_by(&mut self, tip: &str, branch: &str) -> Result<Option<u32>, String> {
        let range = format!("{tip}..{}", origin_ref(branch));
        let after = ask(self.repo, &["rev-list", "--ancestry-path", &range])?;
        let after: HashSet<&str> = after.lines().collect();
        let merges = self.merges(branch)?;
        let first = merges.iter().rfind(|m| after.contains(m.sha.as_str()));
        Ok(first.and_then(|m| m.id))
    }
}

/// How many files `git status` lists. The index is not refreshed. The user may
/// have set git not to list new files, which count all the same.
pub(crate) fn uncommitted(worktree: &Path) -> Result<u64, String> {
    let args = ["status", "--porcelain", "--untracked-files=normal"];
    let files = stdout(worktree, &args)?;
    Ok(files.iter().filter(|b| **b == b'\n').count() as u64)
}

#[cfg(test)]
mod tests;
