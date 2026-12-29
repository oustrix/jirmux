//! Reading a repository with git: nothing in the checkout is written, its index
//! included. What writes or talks to a remote is started where it belongs
//! (`worktree`, `pulls::push`).

use crate::{config, proc};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = Command::new("git");
    cmd.env("PATH", config::augmented_path())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(repo)
        // The user's settings must neither write the index nor start programs.
        // Only the clean filters of `.gitattributes` still run: without them
        // git cannot compare a file on disk with what it stores.
        .args(["-c", "diff.autoRefreshIndex=false"])
        .args(["-c", "core.fsmonitor=false"])
        .args(args);
    proc::output(cmd, "git", Some(TIMEOUT))
}

pub(crate) fn stdout(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = git(repo, args)?;
    if o.status.success() {
        return Ok(o.stdout);
    }
    let said = String::from_utf8_lossy(&o.stderr).trim().to_string();
    Err(if said.is_empty() {
        format!("git {} failed", args[0])
    } else {
        said
    })
}

/// `false` also when git cannot tell.
pub(crate) fn is_ancestor(repo: &Path, old: &str, new: &str) -> bool {
    let args = ["merge-base", "--is-ancestor", old, new];
    git(repo, &args).is_ok_and(|o| o.status.success())
}

/// The trimmed answer; `None` when git fails or says nothing.
pub(crate) fn line(repo: &Path, args: &[&str]) -> Option<String> {
    let text = String::from_utf8_lossy(&stdout(repo, args).ok()?)
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}
