use super::*;
use crate::bitbucket::tests::pr;
use crate::testing::git as run;
use tempfile::TempDir;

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
    fn read(&self, prs: &[Pr]) -> RepoPulls {
        self.read_with(&HashMap::new(), prs)
    }

    fn read_with(&self, targets: &HashMap<String, String>, prs: &[Pr]) -> RepoPulls {
        let tree = TaskRepo {
            dir: "api".into(),
            path: self.repo.clone(),
            repo: self.repo.clone(),
        };
        let site = Site {
            base: "https://git.x.net".into(),
            prs: prs.to_vec(),
        };
        read(&[tree], "K-1", targets, Some(&site)).remove(0)
    }

    fn only(&self, prs: &[Pr]) -> TaskBranch {
        let mut all = self.read(prs).branches;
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
    assert_eq!(
        (b.remote.as_str(), b.to_push, b.push),
        (F, 1, PushState::Ready)
    );
    assert_eq!(way(&b)[0].2, Unpushed);

    f.push("K-1", F);
    let b = f.only(&[]);
    assert_eq!(
        (b.renamable, b.published, b.push),
        (false, true, PushState::Nothing)
    );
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
    assert_eq!(b.steps[1].brings, Some(Brings { commits: 3, own: 1 }));

    f.merge(11, "test", "master");
    f.elsewhere("test", "later");
    f.merge(12, "test", "master");
    // Bitbucket deleted the merged branch.
    run(&f.others, &["push", "-q", "origin", ":feature/K-1"]);
    assert!(push::fetch_all([f.repo.clone()].into()).is_empty());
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
        (branch_id(&f.repo, "feature/K-1-master"), "test".into()),
        (branch_id(&f.repo, "feature/K-1"), "gone".into()),
    ]);
    let all = f.read_with(&mine, &[]);
    assert_eq!(all.branches[1].steps[0].to, "test");
    assert_eq!(all.branches[2].steps[0].to, "test");
}

#[test]
fn pull_requests_are_open_until_merged_or_declined() {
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
    let one = |id, state| pr("api", id, F, "master", state);
    let open = f.only(&[one(7, PrState::Open)]);
    assert_eq!(way(&open), [(F, "master", Open, Some(7))]);
    assert_eq!(
        open.steps[0].pr.as_ref().unwrap().url.as_deref(),
        Some("https://git.x.net/projects/IAAS/repos/api/pull-requests/7")
    );
    for (what, prs) in [
        ("declined", vec![one(7, PrState::Declined)]),
        (
            "another repository",
            vec![pr("web", 7, F, "master", PrState::Open)],
        ),
        (
            "another target",
            vec![pr("api", 7, F, "test", PrState::Open)],
        ),
    ] {
        assert_eq!(way(&f.only(&prs))[0].2, Ready, "{what}");
    }
    // Merged, but the merge is not fetched: no reason to open another one.
    let merged = Pr {
        tip: Some(open.tip.clone()),
        merge: Some("1".repeat(40)),
        closed: Some(Utc::now()),
        ..one(7, PrState::Merged)
    };
    assert_eq!(way(&f.only(&[merged])), [(F, "master", Done, Some(7))]);
}

#[test]
fn a_squash_is_a_merge_and_later_work_starts_over() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    let tip = f.commit("one");
    f.push("K-1", F);
    let made = f.elsewhere("test", "K-1 squashed");
    run(&f.others, &["push", "-q", "origin", ":feature/K-1"]);
    assert!(push::fetch_all([f.repo.clone()].into()).is_empty());
    run(
        &f.repo,
        &[
            "config",
            "remote.origin.url",
            "https://git.x.net/scm/iaas/api",
        ],
    );
    let squash = Pr {
        tip: Some(tip),
        merge: Some(made),
        ..pr("api", 9, F, "test", PrState::Merged)
    };
    let all = f.read(std::slice::from_ref(&squash));
    assert_eq!(all.hosting, Hosting::Ready);
    let b = &all.branches[0];
    assert_eq!(
        way(b),
        [(F, "test", Done, Some(9)), ("test", "master", Ready, None)]
    );
    assert_eq!(b.steps[1].brings, Some(Brings { commits: 1, own: 1 }));
    assert_eq!((b.push, b.to_push), (PushState::Nothing, 0));

    // Not fetched yet: merged, but how far it got is not known.
    let hour = chrono::Duration::hours(1);
    let unknown = |closed| Pr {
        merge: Some("1".repeat(40)),
        closed: Some(closed),
        ..squash.clone()
    };
    // The clock of the server may be behind.
    for closed in [Utc::now() + hour, Utc::now() - hour / 30] {
        let b = f.only(&[unknown(closed)]);
        assert_eq!((way(&b)[0].2, way(&b)[1].2), (Done, Waiting));
    }
    // Or Bitbucket does not name the commit, before the last fetch or after.
    let nameless = Pr {
        merge: None,
        ..unknown(Utc::now() - hour)
    };
    let b = f.only(&[nameless]);
    assert_eq!((way(&b)[0].2, way(&b)[1].2), (Done, Waiting));
    // Merged before the last fetch, which did not bring it: lost.
    let b = f.only(&[unknown(Utc::now() - hour)]);
    assert_eq!((way(&b)[0].2, b.push), (Unpushed, PushState::Ready));

    // `test` was made anew without it.
    let test = "refs/remotes/origin/test";
    let now = run(&f.repo, &["rev-parse", test]);
    run(&f.repo, &["update-ref", test, "origin/master"]);
    let b = f.only(std::slice::from_ref(&squash));
    assert_eq!(way(&b)[0].2, Unpushed);
    run(&f.repo, &["update-ref", test, &now]);

    let tree = f.worktree("base", &["test"]);
    let site = Site {
        base: "https://git.x.net".into(),
        prs: vec![],
    };
    let asked = &sources(&[tree], "K-1", &site)[0];
    assert_eq!(asked.branches, [F.to_string()].into());
    assert_eq!(asked.staging.as_deref(), Some("test"));
    assert_eq!(
        (&*asked.origin.project, &*asked.origin.slug),
        ("iaas", "api")
    );

    // On to master, which git does see.
    let bitbucket = "https://git.x.net/scm/iaas/api";
    for url in [f.origin.to_str().unwrap(), bitbucket] {
        run(&f.repo, &["config", "remote.origin.url", url]);
        if url != bitbucket {
            f.merge(11, "test", "master");
        }
    }
    let b = f.only(std::slice::from_ref(&squash));
    assert_eq!(way(&b)[1], ("test", "master", Done, Some(11)));

    f.commit("two");
    let b = f.only(&[squash]);
    assert_eq!((way(&b)[0].2, b.push), (Unpushed, PushState::Ready));
}

#[test]
fn a_repository_may_be_on_another_server() {
    let f = Fx::new();
    let url = ["config", "remote.origin.url", "git@github.com:iaas/api"];
    run(&f.repo, &url);
    assert_eq!(f.read(&[]).hosting, Hosting::Elsewhere);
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
    // The user may have set git not to list new files.
    run(&f.repo, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(a.path.join("new"), "x").unwrap();
    std::fs::write(a.path.join("new 2"), "x").unwrap();
    let all = read(&[a, b, c], "K-1", &HashMap::new(), None).remove(0);
    assert_eq!(all.detached, ["c"]);
    let (k, test) = (&all.branches[0], &all.branches[1]);
    assert_eq!(
        (
            k.worktree.as_ref().map(|t| t.dir.as_str()),
            k.uncommitted,
            k.push
        ),
        (Some("a"), 2, PushState::Nothing)
    );
    assert_eq!((test.name.as_str(), test.push), ("test", PushState::Base));
    assert!(test.steps.is_empty());
}

#[test]
fn a_repository_without_origin_has_no_way() {
    let f = Fx::new();
    f.branch("K-1", "master");
    run(&f.repo, &["remote", "remove", "origin"]);
    let all = f.read(&[]);
    assert_eq!(all.origin, None);
    assert_eq!(all.branches[0].push, PushState::NoOrigin);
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
        own.pull_request(None, 2),
        "https://h/users/me/repos/x/pull-requests/2"
    );
}

#[test]
fn a_merge_on_the_branch_itself_has_to_get_there_too() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    f.commit("one");
    f.push("K-1", F);
    f.merge(10, F, "test");
    assert_eq!(way(&f.only(&[]))[0], (F, "test", Done, Some(10)));

    // `test` has master's commit, but not the merge with its resolution.
    f.elsewhere("test", "hot");
    f.merge(11, "test", "master");
    run(
        &f.repo,
        &["merge", "-q", "--no-ff", "-m", "resolved", "origin/master"],
    );
    let b = f.only(&[]);
    assert_eq!(way(&b)[0].2, Unpushed);
    assert_eq!(way(&b)[1].2, Waiting);
    f.push("K-1", F);
    assert_eq!(way(&f.only(&[]))[0].2, Ready);
    let open = [pr("api", 12, F, "test", PrState::Open)];
    // The fixture's `origin` is a path, which no answer of Bitbucket matches.
    let url = "ssh://git@git.x.net:7999/iaas/api.git";
    run(&f.repo, &["config", "remote.origin.url", url]);
    let b = f.read(&open);
    assert_eq!(b.origin.as_deref(), Some("IAAS/api"));
    assert_eq!(way(&b.branches[0])[0], (F, "test", Open, Some(12)));
}

#[test]
fn a_merge_made_in_a_terminal_counts() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    f.commit("one");
    f.push("K-1", F);
    f.take("test");
    let theirs = format!("origin/{F}");
    run(&f.others, &["merge", "-q", "--no-ff", "--no-edit", &theirs]);
    run(&f.others, &["push", "-q", "origin", "test"]);
    run(&f.repo, &["fetch", "-q"]);
    let b = f.only(&[]);
    assert_eq!(way(&b)[0], (F, "test", Done, None));
    assert_eq!(way(&b)[1].2, Ready);
    let from = |message: &str| parse_merge(&format!("sha\x1f{message}")).unwrap().from;
    assert_eq!(from("Merge branch 'a/b' into test"), Some("a/b".into()));
    assert_eq!(
        from("Merge branch 'a' of ssh://h/r into test"),
        Some("a".into())
    );
    assert_eq!(from("Something else"), None);
}

#[test]
fn a_task_merged_twice_is_not_the_staging_branch() {
    let f = Fx::new();
    f.branch("K-1", "master");
    for id in [1, 2] {
        f.commit("more");
        f.push("K-1", F);
        f.merge(id, F, "master");
    }
    f.commit("last");
    let b = f.only(&[]);
    assert_eq!((b.remote.as_str(), b.push), (F, PushState::Ready));
    assert_eq!(way(&b), [(F, "master", Unpushed, None)]);
}

#[test]
fn a_failed_fetch_is_not_a_fetch() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    assert!(push::fetch_all([f.repo.clone()].into()).is_empty());
    assert!(f.read(&[]).fetched.is_some());
    // One branch says nothing about the others.
    run(&f.repo, &["fetch", "-q", "origin", "master"]);
    assert_eq!(f.read(&[]).fetched, None);
    assert!(push::fetch_all([f.repo.clone()].into()).is_empty());
    std::fs::rename(&f.origin, f.dir.path().join("away")).unwrap();
    assert_eq!(push::fetch_all([f.repo.clone()].into()).len(), 1);
    assert_eq!(f.read(&[]).fetched, None);
}

#[test]
fn a_failure_of_git_is_told() {
    let f = Fx::new();
    let tree = f.worktree("a", &["-b", "K-1", "master"]);
    let read =
        |tree: &TaskRepo| read(std::slice::from_ref(tree), "K-1", &HashMap::new(), None).remove(0);
    assert_eq!(read(&tree).error, None);
    let head = f.repo.join(".git/refs/remotes/origin/master");
    std::fs::create_dir_all(head.parent().unwrap()).unwrap();
    std::fs::write(&head, "1234567890123456789012345678901234567890\n").unwrap();
    let broken = read(&tree);
    assert!(broken.error.is_some(), "{broken:?}");
    assert!(broken.branches.is_empty());
    std::fs::rename(&f.repo, f.dir.path().join("moved")).unwrap();
    assert!(read(&tree).error.is_some());
}

#[test]
fn hooks_run_in_the_worktree_of_the_branch() {
    let f = Fx::new();
    let tree = f.worktree("a", &["-b", "K-1", "master"]);
    let hooks = f.dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let told = f.dir.path().join("told");
    let body = format!("pwd -P > '{}'", told.display());
    crate::testing::script(&hooks.join("pre-push"), &body);
    run(
        &f.repo,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let tip = f.commit_in(&tree.path, "one");
    let trees = [tree.clone()];
    let place = worktree_of(&trees, &f.repo, "K-1").unwrap().unwrap();
    push::push(place, "K-1", F, &tip).unwrap();
    let ran_in = std::fs::read_to_string(told).unwrap();
    assert_eq!(Path::new(ran_in.trim()), worktree::canon(&tree.path));
    assert_eq!(worktree_of(&trees, &f.repo, "other"), Ok(None));
    std::fs::remove_file(tree.path.join(".git")).unwrap();
    assert!(worktree_of(&trees, &f.repo, "K-1").is_err());
}

#[test]
fn an_upstream_the_branch_was_made_from_is_not_where_it_goes() {
    let f = Fx::new();
    run(&f.others, &["push", "-q", "origin", "master:master-prod"]);
    run(&f.repo, &["fetch", "-q"]);
    let tracked = [
        "checkout",
        "-q",
        "--track",
        "-b",
        "K-1",
        "origin/master-prod",
    ];
    run(&f.repo, &tracked);
    f.commit("one");
    let b = f.only(&[]);
    assert_eq!(
        (b.remote.as_str(), b.renamable, b.published),
        (F, true, false)
    );
    // Nor when the reflog has forgotten.
    std::fs::remove_file(f.repo.join(".git/logs/refs/heads/K-1")).unwrap();
    assert_eq!(f.only(&[]).remote, F);
    // Its own name on `origin` is one, wherever it was made from.
    f.push("K-1", F);
    assert_eq!(
        (f.only(&[]).remote.as_str(), f.only(&[]).renamable),
        (F, false)
    );
}

#[test]
fn commits_only_origin_has_count_too() {
    let f = Fx::new();
    run(
        &f.repo,
        &[
            "config",
            "remote.origin.url",
            "ssh://git@git.x.net:7999/iaas/api.git",
        ],
    );
    let url = f.origin.to_str().unwrap().to_string();
    let fetch = || {
        run(
            &f.repo,
            &["fetch", "-q", &url, "+refs/heads/*:refs/remotes/origin/*"],
        )
    };
    // Somebody pushed the branch; the one made here has nothing yet.
    run(&f.others, &["push", "-q", "origin", "master:feature/K-1"]);
    f.elsewhere(F, "theirs");
    fetch();
    f.branch("K-1", "master");
    let open = [pr("api", 12, F, "master", PrState::Open)];
    let b = f.only(&open);
    assert_eq!((b.published, b.to_push, b.behind), (true, 0, 1));
    assert_eq!(way(&b), [(F, "master", Open, Some(12))]);
    assert_eq!(way(&f.only(&[]))[0].2, Ready);
}

#[test]
fn an_open_pull_request_of_a_branch_gone_from_origin_waits_for_a_push() {
    let f = Fx::new();
    run(
        &f.repo,
        &[
            "config",
            "remote.origin.url",
            "ssh://git@git.x.net:7999/iaas/api.git",
        ],
    );
    f.branch("K-1", "master");
    f.commit("one");
    let open = [pr("api", 12, F, "master", PrState::Open)];
    assert_eq!(way(&f.only(&open)), [(F, "master", Unpushed, Some(12))]);
}

#[test]
fn a_merge_of_the_local_branch_counts() {
    let f = Fx::new();
    f.through_test();
    f.branch("K-1", "master");
    f.commit("one");
    f.push("K-1", F);
    run(&f.repo, &["checkout", "-q", "-b", "test", "origin/test"]);
    run(&f.repo, &["merge", "-q", "--no-ff", "--no-edit", "K-1"]);
    run(&f.repo, &["push", "-q", "origin", "test"]);
    run(&f.repo, &["checkout", "-q", "K-1"]);
    let b = f.only(&[]);
    assert_eq!(way(&b)[0], (F, "test", Done, None));
    assert_eq!(way(&b)[1].2, Ready);
    assert_eq!(b.steps[1].brings.as_ref().unwrap().own, 1);
}

#[test]
fn whose_an_upstream_is() {
    let f = Fx::new();
    for name in ["master-prod", "bugfix/K-1", "feature/K-0"] {
        let to = format!("master:{name}");
        run(&f.others, &["push", "-q", "origin", &to]);
    }
    run(&f.repo, &["fetch", "-q"]);
    let made = |args: &[&str]| {
        run(&f.repo, &["checkout", "-q", "--detach", "origin/master"]);
        for b in ["K-1", "K-0"] {
            let _ = git(&f.repo, &["branch", "-q", "-D", b]);
        }
        run(&f.repo, &["branch", "-q", "K-0", "origin/feature/K-0"]);
        run(&f.repo, &[&["checkout", "-q", "-b", "K-1"], args].concat());
        let b = f.only(&[]);
        (b.remote, b.renamable)
    };
    // The task's branch, only named otherwise here.
    assert_eq!(made(&["origin/bugfix/K-1"]), ("bugfix/K-1".into(), false));
    // As `git branch -a` spells it.
    assert_eq!(made(&["remotes/origin/master-prod"]), (F.into(), true));
    assert_eq!(made(&["refs/remotes/origin/master-prod"]), (F.into(), true));
    // Inherited from the local branch it was made from.
    run(&f.repo, &["config", "branch.autoSetupMerge", "inherit"]);
    assert_eq!(made(&["K-0"]), (F.into(), true));
}

#[test]
fn a_promotion_counts_commits_only_origin_has() {
    let f = Fx::new();
    f.through_test();
    run(&f.others, &["push", "-q", "origin", "master:feature/K-1"]);
    f.elsewhere(F, "theirs");
    f.merge(10, F, "test");
    f.branch("K-1", "master");
    let b = f.only(&[]);
    assert_eq!((b.to_push, b.behind), (0, 1));
    assert_eq!(way(&b)[0], (F, "test", Done, Some(10)));
    assert_eq!(way(&b)[1].2, Ready);
    assert_eq!(b.steps[1].brings.as_ref().unwrap().own, 1);
}
