//! The two commands that talk to `origin`, each only behind the user's click:
//! a push that is never forced, and a fetch.

use super::{Route, read_branches};
use crate::commands::CmdError;
use crate::git::{git, line};
use crate::{config, proc};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// A push may run the repository's hooks.
const TIMEOUT: Duration = Duration::from_secs(300);
const DETAIL_MAX: usize = 600;

/// Git that may use the network but asks nothing: nobody sees a prompt.
fn remote_git(repo: &Path, args: &[&str]) -> Result<(), CmdError> {
    let ssh = std::env::var("GIT_SSH_COMMAND")
        .ok()
        .or_else(|| line(repo, &["config", "--get", "core.sshCommand"]))
        .unwrap_or_else(|| "ssh".into());
    let mut cmd = Command::new("git");
    cmd.env("PATH", config::augmented_path())
        // Its messages are told apart below.
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env(
            "GIT_SSH_COMMAND",
            format!("{ssh} -o BatchMode=yes -o ConnectTimeout=15"),
        )
        .arg("-C")
        .arg(repo)
        .args(args);
    let out = proc::output(cmd, "git", Some(TIMEOUT))?;
    if out.status.success() {
        return Ok(());
    }
    Err(explain(&String::from_utf8_lossy(&out.stderr)))
}

/// What went wrong in words, with git's own lines as the detail.
fn explain(stderr: &str) -> CmdError {
    // Only what ssh and git say: a hook's tests may fail with the same words.
    let says = |starts: &[&str], words: &[&str]| {
        stderr
            .lines()
            .map(str::trim)
            .any(|l| starts.iter().any(|p| l.starts_with(p)) && words.iter().any(|w| l.contains(w)))
    };
    // `user@host: Permission denied (publickey,password).`
    let denied = stderr
        .lines()
        .filter_map(|l| l.split_once("Permission denied ("))
        .any(|(_, how)| {
            [
                "publickey",
                "password",
                "keyboard-interactive",
                "gssapi",
                "hostbased",
            ]
            .iter()
            .any(|m| how.starts_with(m))
        });
    let behind = ["(fetch first)", "(non-fast-forward)", "(stale info)"];
    let unreachable = [
        "Could not resolve host",
        "timed out",
        "Connection refused",
        "No route to host",
        "Network is unreachable",
        "Network is down",
    ];
    let message = if says(&["! [rejected]"], &behind) {
        "origin has commits that are not here. Pull them in a terminal, then push again."
    } else if denied
        || says(
            &["Received disconnect"],
            &["Too many authentication failures"],
        )
    {
        "The server did not accept your SSH key. Add it with ssh-add, then try again."
    } else if says(&["Host key verification failed"], &[""]) {
        "The server's SSH key is not known. Connect to it once in a terminal, then try again."
    } else if says(&["ssh: ", "fatal: ", "Connection "], &unreachable) {
        "The server cannot be reached. Check the network and the VPN."
    } else if says(&["! [remote rejected]"], &[""]) {
        "The server refused the push."
    } else {
        "Git failed."
    };
    // The advice git adds is about commands, not about this app.
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("hint:") && !l.starts_with("To "))
        .collect();
    // The reason comes last, after what a hook printed.
    let said = lines.join("\n");
    let skip = said.chars().count().saturating_sub(DETAIL_MAX);
    let said = said.chars().skip(skip).collect();
    CmdError::new("git_failed", message).with_detail(said)
}

/// Pushes `tip` of the branch `branch` to `remote` on `origin` and makes that
/// the branch's upstream. `repo` is the worktree it is checked out in, if any:
/// hooks look at the files there. Refused when `remote` is a base branch, or
/// when the branch is no longer at `tip`, the commit the user saw.
pub fn push(repo: &Path, branch: &str, remote: &str, tip: &str) -> Result<(), CmdError> {
    let (from, to) = (
        format!("refs/heads/{branch}"),
        format!("refs/heads/{remote}"),
    );
    for name in [&from, &to] {
        let valid = git(repo, &["check-ref-format", name])?;
        if !valid.status.success() {
            let name = name.trim_start_matches("refs/heads/");
            return Err(format!("Not a branch name: {name}").into());
        }
    }
    let (_, all) = read_branches(repo)?;
    let (route, _) = Route::read(repo, &all)?;
    if let Some(base) = [branch, remote].into_iter().find(|b| route.is_base(b)) {
        return Err(format!("jirmux does not push to {base}").into());
    }
    if line(repo, &["rev-parse", "--verify", "--quiet", &from]).as_deref() != Some(tip) {
        return Err(CmdError::new(
            "branch_moved",
            "The branch has new commits. Look at them, then push again.",
        ));
    }
    let args = [
        "push",
        "--no-follow-tags",
        "--recurse-submodules=no",
        "origin",
        // The commit, not the branch: an agent may commit at this very moment.
        &format!("{tip}:{to}"),
    ];
    remote_git(repo, &args)?;
    let upstream = format!("--set-upstream-to=origin/{remote}");
    remote_git(repo, &["branch", "--quiet", &upstream, branch]).map_err(|e| CmdError {
        message: format!("Pushed to {remote}, but git could not make it the branch's upstream."),
        ..e
    })
}

/// Fetches all of `repos` at once; what failed, by path.
pub fn fetch_all(repos: BTreeSet<PathBuf>) -> HashMap<PathBuf, CmdError> {
    std::thread::scope(|s| {
        let all: Vec<_> = repos
            .iter()
            .map(|r| {
                (
                    r,
                    s.spawn(|| remote_git(r, &["fetch", "--quiet", "--prune", "origin"])),
                )
            })
            .collect();
        all.into_iter()
            .filter_map(|(r, t)| Some((r.clone(), t.join().expect("does not panic").err()?)))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fx;
    use super::*;
    use crate::testing::git as run;

    fn at_origin(f: &Fx, branch: &str) -> Option<String> {
        line(&f.origin, &["rev-parse", "--verify", "--quiet", branch])
    }

    #[test]
    fn the_first_push_sets_the_upstream_and_only_that_branch_goes() {
        let f = Fx::new();
        f.branch("K-1", "master");
        let tip = f.commit("one");
        run(&f.repo, &["tag", "-a", "v1", "-m", "v1"]);
        run(&f.repo, &["config", "push.followTags", "true"]);
        push(&f.repo, "K-1", "feature/K-1", &tip).unwrap();
        assert_eq!(at_origin(&f, "feature/K-1"), Some(tip));
        assert_eq!(at_origin(&f, "K-1"), None);
        assert_eq!(at_origin(&f, "v1"), None);
        let upstream = run(&f.repo, &["rev-parse", "--abbrev-ref", "K-1@{upstream}"]);
        assert_eq!(upstream, "origin/feature/K-1");
    }

    #[test]
    fn what_origin_has_is_never_overwritten() {
        let f = Fx::new();
        f.branch("K-1", "master");
        let first = f.commit("one");
        push(&f.repo, "K-1", "feature/K-1", &first).unwrap();
        // Even when the user's settings ask for it.
        let forced = "+refs/heads/*:refs/heads/*";
        run(&f.repo, &["config", "remote.origin.push", forced]);
        run(
            &f.repo,
            &["commit", "-q", "--amend", "--allow-empty", "-m", "another"],
        );
        let amended = run(&f.repo, &["rev-parse", "HEAD"]);
        let e = push(&f.repo, "K-1", "feature/K-1", &amended).unwrap_err();
        assert_eq!(e.code, "git_failed");
        assert!(e.message.contains("commits that are not here"), "{e:?}");
        assert!(e.detail.unwrap().contains("[rejected]"));
        assert_eq!(at_origin(&f, "feature/K-1"), Some(first));
    }

    #[test]
    fn base_branches_bad_names_and_moved_branches_are_refused() {
        let f = Fx::new();
        f.branch("K-1", "master");
        let old = f.commit("one");
        let tip = f.commit("two");
        let e = |branch, remote, tip: &str| push(&f.repo, branch, remote, tip).unwrap_err();
        for base in ["master", "test", "main"] {
            assert!(e("K-1", base, &tip).message.contains("does not push to"));
        }
        assert!(e("master", "x", &tip).message.contains("does not push to"));
        for bad in ["", "a b", "a..b", "x:refs/heads/master", "refs/heads/"] {
            assert!(
                e("K-1", bad, &tip).message.contains("Not a branch name"),
                "{bad}"
            );
        }
        assert_eq!(e("K-1", "feature/K-1", &old).code, "branch_moved");
        assert_eq!(at_origin(&f, "feature/K-1"), None);
    }

    #[test]
    fn fetch_brings_news_and_tells_what_failed() {
        let f = Fx::new();
        let new = f.elsewhere("test", "theirs");
        assert_ne!(
            line(&f.repo, &["rev-parse", "origin/test"]),
            Some(new.clone())
        );
        let gone = f.dir.path().join("gone");
        let failed = fetch_all([f.repo.clone(), gone.clone()].into());
        assert_eq!(failed.keys().collect::<Vec<_>>(), [&gone]);
        assert_eq!(line(&f.repo, &["rev-parse", "origin/test"]), Some(new));
    }

    #[test]
    fn failures_are_told_in_words() {
        let say = |stderr: &str| explain(stderr).message;
        let key = "git@h: Permission denied (publickey).\nfatal: Could not read from remote";
        assert!(say(key).contains("ssh-add"));
        let dns = "ssh: Could not resolve hostname h: nodename nor servname provided";
        assert!(say(dns).contains("VPN"));
        let slow = "ssh: connect to host h port 22: Operation timed out";
        assert!(say(slow).contains("VPN"));
        let tests = "FAIL: dial tcp: Connection refused, timed out\n\
                     open x: Permission denied (os error 13)\n"
            .repeat(20);
        let e = explain(&format!("{tests}error: failed to push some refs to 'x'"));
        assert_eq!(e.message, "Git failed.");
        assert!(
            e.detail
                .unwrap()
                .ends_with("error: failed to push some refs to 'x'")
        );
        assert!(say("Host key verification failed.").contains("not known"));
        let hook = " ! [remote rejected] K-1 -> K-1 (pre-receive hook declined)";
        assert!(say(hook).contains("refused"));
        let e = explain("To ssh://h/r\nerror: odd\nhint: read the manual\n");
        assert_eq!(
            (e.message.as_str(), e.detail.as_deref()),
            ("Git failed.", Some("error: odd"))
        );
    }

    #[test]
    fn an_upstream_that_cannot_be_set_is_told() {
        let f = Fx::new();
        f.branch("K-1", "master");
        let tip = f.commit("one");
        std::fs::write(f.repo.join(".git/config.lock"), "").unwrap();
        let e = push(&f.repo, "K-1", "fix/x", &tip).unwrap_err();
        assert_eq!(e.code, "git_failed");
        assert!(e.message.starts_with("Pushed to fix/x, but"), "{e:?}");
        assert_eq!(at_origin(&f, "fix/x"), Some(tip));
    }
}
