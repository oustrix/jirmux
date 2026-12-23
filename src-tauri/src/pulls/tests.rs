use super::seen::seen;
use super::*;
use std::process::Command;
use tempfile::TempDir;

pub(super) fn run(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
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

/// A repository `api` with `master` and `test`, its bare `origin`, and a clone
/// where others work.
pub(super) struct Fx {
    pub dir: TempDir,
    pub repo: PathBuf,
    pub origin: PathBuf,
    others: PathBuf,
}

impl Fx {
    pub fn new() -> Fx {
        let dir = TempDir::new().unwrap();
        let at = |n: &str| dir.path().join(n);
        let f = Fx {
            repo: at("api"),
            origin: at("iaas/api.git"),
            others: at("others"),
            dir,
        };
        let url = f.origin.to_str().unwrap();
        run(f.dir.path(), &["init", "-q", "--bare", "-b", "master", url]);
        run(f.dir.path(), &["clone", "-q", url, "others"]);
        run(&f.others, &["checkout", "-q", "-b", "master"]);
        f.commit_in(&f.others, "init");
        run(
            &f.others,
            &["push", "-q", "origin", "master", "master:test"],
        );
        run(f.dir.path(), &["clone", "-q", url, "api"]);
        f
    }

    fn commit_in(&self, dir: &Path, msg: &str) -> String {
        run(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
        run(dir, &["rev-parse", "HEAD"])
    }

    pub fn commit(&self, msg: &str) -> String {
        self.commit_in(&self.repo, msg)
    }

    /// Checked out in the repository itself.
    pub fn branch(&self, name: &str, from: &str) {
        let from = format!("origin/{from}");
        run(
            &self.repo,
            &["checkout", "-q", "--no-track", "-b", name, &from],
        );
    }

    /// Somebody's commit on `origin`, which is not fetched.
    pub fn elsewhere(&self, branch: &str, msg: &str) -> String {
        self.take(branch);
        let sha = self.commit_in(&self.others, msg);
        run(&self.others, &["push", "-q", "origin", branch]);
        sha
    }

    fn take(&self, branch: &str) {
        run(&self.others, &["fetch", "-q"]);
        let from = format!("origin/{branch}");
        run(
            &self.others,
            &["checkout", "-q", "--no-track", "-B", branch, &from],
        );
    }

    /// Bitbucket merges a pull request, and it is fetched.
    fn merge(&self, id: u32, from: &str, to: &str) {
        self.take(to);
        let msg = format!("Pull request #{id}: Title\n\nMerge in IAAS/api from {from} to {to}\n");
        let theirs = format!("origin/{from}");
        run(
            &self.others,
            &["merge", "-q", "--no-ff", "-m", &msg, &theirs],
        );
        run(&self.others, &["push", "-q", "origin", to]);
        run(&self.repo, &["fetch", "-q"]);
    }

    /// Two earlier changes went through `test` to `master`.
    fn through_test(&self) {
        for id in [1, 3] {
            self.elsewhere("test", "theirs");
            self.merge(id + 1, "test", "master");
        }
    }

    fn push(&self, branch: &str, remote: &str) {
        let tip = run(&self.repo, &["rev-parse", branch]);
        push::push(&self.repo, branch, remote, &tip).unwrap();
    }

    fn worktree(&self, dir: &str, args: &[&str]) -> TaskRepo {
        let path = self.dir.path().join("K-1").join(dir);
        let mut all = vec!["worktree", "add", "-q", path.to_str().unwrap()];
        all.extend(args);
        run(&self.repo, &all);
        TaskRepo {
            dir: dir.into(),
            path,
            repo: self.repo.clone(),
        }
    }

    /// The task has the repository itself as its only worktree.
    fn read(&self, seen: &[Seen]) -> RepoPulls {
        self.read_with(&HashMap::new(), seen)
    }

    fn read_with(&self, targets: &HashMap<String, String>, seen: &[Seen]) -> RepoPulls {
        let tree = TaskRepo {
            dir: "api".into(),
            path: self.repo.clone(),
            repo: self.repo.clone(),
        };
        read(&[tree], "K-1", targets, seen).remove(0)
    }

    fn only(&self, seen: &[Seen]) -> TaskBranch {
        let mut all = self.read(seen).branches;
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }
}

fn way(b: &TaskBranch) -> Vec<(&str, &str, StepState, Option<u32>)> {
    b.steps
        .iter()
        .map(|s| (&*s.from, &*s.to, s.state, s.pr.as_ref().map(|p| p.id)))
        .collect()
}

use StepState::*;
const F: &str = "feature/K-1";

#[test]
fn a_branch_goes_through_test_to_master() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    let b = f.only(&[]);
    // Fresh: in `test` already, but nobody merged it.
    assert_eq!(
        way(&b),
        [
            (F, "test", Nothing, None),
            ("test", "master", Waiting, None)
        ]
    );
    assert_eq!((b.renamable, b.published, b.to_push), (true, false, 0));

    f.commit("one");
    let b = f.only(&[]);
    assert_eq!((b.remote.as_str(), b.to_push), (F, 1));
    assert_eq!(way(&b)[0].2, Unpushed);

    f.push("K-1", F);
    let b = f.only(&[]);
    assert_eq!((b.renamable, b.published, b.to_push), (false, true, 0));
    assert_eq!(way(&b)[0].2, Ready);

    f.merge(10, F, "test");
    f.elsewhere("test", "theirs");
    f.elsewhere("test", "theirs too");
    run(&f.repo, &["fetch", "-q"]);
    let b = f.only(&[]);
    assert_eq!(
        way(&b),
        [(F, "test", Done, Some(10)), ("test", "master", Ready, None)]
    );
    assert_eq!((b.steps[1].commits, b.steps[1].own), (3, 1));

    f.merge(11, "test", "master");
    f.elsewhere("test", "later");
    f.merge(12, "test", "master");
    // Bitbucket deleted the merged branch.
    run(&f.repo, &["push", "-q", "origin", ":feature/K-1"]);
    let b = f.only(&[]);
    assert_eq!(
        way(&b),
        [
            (F, "test", Done, Some(10)),
            ("test", "master", Done, Some(11))
        ]
    );
    assert_eq!((b.published, b.to_push), (false, 0));

    // More work after the merge starts over.
    f.commit("two");
    let b = f.only(&[]);
    assert_eq!(way(&b)[0].2, Unpushed);
    assert_eq!(way(&b)[1].2, Waiting);
    assert_eq!(b.to_push, 1);
}

#[test]
fn without_a_staging_branch_the_base_is_the_target() {
    let f = Fx::new();
    f.elsewhere("test", "theirs");
    run(&f.repo, &["fetch", "-q"]);
    f.branch("feature/K-1-master", "master");
    f.commit("one");
    f.branch("feature/K-1", "test");
    f.commit("one");
    f.branch("feature/K-10", "test");
    f.branch("other", "test");
    let all = f.read(&[]);
    // `other` is checked out in the task; `K-10` is another task's.
    let names: Vec<_> = all
        .branches
        .iter()
        .map(|b| (&*b.name, b.worktree.is_some()))
        .collect();
    assert_eq!(
        names,
        [
            ("other", true),
            ("feature/K-1", false),
            ("feature/K-1-master", false)
        ]
    );
    assert_eq!(way(&all.branches[1]), [(F, "test", Unpushed, None)]);
    let master = &all.branches[2];
    assert_eq!(
        way(master),
        [("feature/K-1-master", "master", Unpushed, None)]
    );
    assert_eq!(master.targets, ["master", "test"]);

    let mine = HashMap::from([
        (target_key(&f.repo, "feature/K-1-master"), "test".into()),
        (target_key(&f.repo, "feature/K-1"), "gone".into()),
    ]);
    let all = f.read_with(&mine, &[]);
    assert_eq!(all.branches[1].steps[0].to, "test");
    assert_eq!(all.branches[2].steps[0].to, "test");
}

#[test]
fn pull_requests_of_chats_are_open_until_merged_or_declined() {
    let f = Fx::new();
    run(
        &f.repo,
        &[
            "config",
            "remote.origin.url",
            "ssh://git@git.x.net/iaas/api.git",
        ],
    );
    f.branch("K-1", "master");
    f.commit("one");
    run(
        &f.repo,
        &["update-ref", "refs/remotes/origin/feature/K-1", "HEAD"],
    );
    let one = |id, state| seen("api", id, F, "master", state);
    let open = f.only(&[one(7, SeenState::Open)]);
    assert_eq!(way(&open), [(F, "master", Open, Some(7))]);
    assert_eq!(
        open.steps[0].pr.as_ref().unwrap().url.as_deref(),
        Some("https://git.x.net/projects/IAAS/repos/api/pull-requests/7")
    );
    for (what, seen) in [
        ("declined", vec![one(7, SeenState::Declined)]),
        (
            "the last is declined",
            vec![one(6, SeenState::Open), one(7, SeenState::Declined)],
        ),
        (
            "another repository",
            vec![seen("web", 7, F, "master", SeenState::Open)],
        ),
        (
            "another target",
            vec![seen("api", 7, F, "test", SeenState::Open)],
        ),
    ] {
        assert_eq!(way(&f.only(&seen))[0].2, Ready, "{what}");
    }
    // Merged, but the merge is not fetched: no reason to open another one.
    let merged = f.only(&[one(7, SeenState::Merged)]);
    assert_eq!(way(&merged), [(F, "master", Open, Some(7))]);
}

#[test]
fn the_upstream_names_the_remote_branch_unless_it_is_a_base() {
    let f = Fx::new();
    f.branch("K-1", "master");
    f.commit("one");
    f.push("K-1", "fix/other-name");
    run(
        &f.repo,
        &["commit", "-q", "--amend", "--allow-empty", "-m", "x"],
    );
    let b = f.only(&[]);
    assert_eq!((b.remote.as_str(), b.renamable), ("fix/other-name", false));
    assert_eq!((b.to_push, b.behind), (1, 1));

    run(&f.repo, &["branch", "-q", "-u", "origin/master"]);
    let b = f.only(&[]);
    assert_eq!((b.remote.as_str(), b.renamable), (F, true));
    assert_eq!(b.to_push, 1);
}

#[test]
fn worktrees_on_a_base_branch_or_on_none_and_uncommitted_files() {
    let f = Fx::new();
    let a = f.worktree("a", &["-b", "K-1", "master"]);
    let b = f.worktree("b", &["test"]);
    let c = f.worktree("c", &["--detach"]);
    std::fs::write(a.path.join("new"), "x").unwrap();
    std::fs::write(a.path.join("new 2"), "x").unwrap();
    let all = read(&[a, b, c], "K-1", &HashMap::new(), &[]).remove(0);
    assert_eq!(all.detached, ["c"]);
    let (k, test) = (&all.branches[0], &all.branches[1]);
    assert_eq!(
        (
            k.worktree.as_ref().map(|t| t.dir.as_str()),
            k.uncommitted,
            k.base
        ),
        (Some("a"), 2, false)
    );
    assert_eq!((test.name.as_str(), test.base), ("test", true));
    assert!(test.steps.is_empty());
}

#[test]
fn a_repository_without_origin_has_no_way() {
    let f = Fx::new();
    f.branch("K-1", "master");
    run(&f.repo, &["remote", "remove", "origin"]);
    let all = f.read(&[]);
    assert_eq!(all.origin, None);
    assert!(all.branches[0].steps.is_empty());
}

#[test]
fn keys_are_whole() {
    for (name, yes) in [
        ("K-1", true),
        ("feature/k-1-master", true),
        ("feature/K-1_test", true),
        ("K-10", false),
        ("AK-1", false),
        ("K-10-and-K-1", true),
    ] {
        assert_eq!(names_task(name, "K-1"), yes, "{name}");
    }
}

#[test]
fn origins() {
    let o = |url| Origin::parse(url).map(|o| (o.host, o.project, o.slug));
    let api = Some(("h.net".into(), "iaas".into(), "api".into()));
    assert_eq!(o("ssh://git@h.net:7999/iaas/api.git"), api);
    assert_eq!(o("https://u@h.net/scm/iaas/api.git/"), api);
    assert_eq!(o("git@h.net:iaas/api"), api);
    assert_eq!(o("api"), None);
    let own = Origin::parse("ssh://git@h/~me/x.git").unwrap();
    assert_eq!(
        own.pull_request(2),
        "https://h/users/me/repos/x/pull-requests/2"
    );
}
