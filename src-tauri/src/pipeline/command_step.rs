//! Runs the command of a step in one worktree: its exit code is the verdict, and no
//! model has a say in it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Commits;
use super::result::tidy_text;
use crate::analysis::agent::Cancel;
use crate::analysis::store::{private_dir, private_file};
use crate::config;
use crate::launch::{exports, shell_quote};
use crate::proc::{Unfinished, kill_group, wait_group};

/// How long the command may take in one repository.
pub const TIMEOUT: Duration = Duration::from_secs(900);
/// So much of the end of its output is kept, in bytes.
const TAIL: u64 = 8 * 1024;

/// What the command did in a repository.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct CommandRun {
    pub repo: String,
    pub outcome: CommandOutcome,
    /// The end of what it printed, where it has failed.
    pub output: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum CommandOutcome {
    Passed,
    Failed {
        code: i32,
    },
    /// It has no new commits.
    Unchanged,
    /// It has no `when_file`.
    NoFile,
}

impl CommandRun {
    pub fn has_failed(&self) -> bool {
        matches!(self.outcome, CommandOutcome::Failed { .. })
    }

    /// Without an output: it has passed, or did not have to run.
    pub fn none(repo: &str, outcome: CommandOutcome) -> CommandRun {
        CommandRun {
            repo: repo.into(),
            outcome,
            output: String::new(),
        }
    }
}

/// A command that has ended in every repository.
#[derive(Clone, Debug)]
pub struct Commanded {
    pub runs: Vec<CommandRun>,
    /// Where all of them were from its beginning to its end.
    pub commits: Commits,
}

/// Why it says nothing about the code.
#[derive(Clone, Debug, PartialEq)]
pub enum Broken {
    /// By jirmux.
    Stopped,
    Other(String),
}

/// What to run, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub step: String,
    pub repo: String,
    pub tree: PathBuf,
    /// The commit the task started from, `JIRMUX_START` to the command.
    pub start: String,
    pub command: String,
}

/// `env`: the user's variables. `dir`: where the output is kept.
pub fn run(
    task: &Task,
    env: &BTreeMap<String, String>,
    dir: &Path,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<CommandRun, Broken> {
    let Task { repo, command, .. } = task;
    let other = |e: std::io::Error| Broken::Other(format!("Cannot run the command: {e}"));
    // Of the step alone: another may run beside it.
    let dir = dir.join(&task.step);
    private_dir(&dir).map_err(other)?;
    let path = dir.join(format!("{repo}.log"));
    let log = private_file(&path, true).map_err(other)?;
    // What zsh cannot read ends with 1, as a finding does. Its code tells nothing here
    // either: it is 1 for a sound `! grep …` too, but then nothing is said.
    let parsed = Command::new("zsh")
        .args(["-fnc", command])
        .env("PATH", config::augmented_path())
        .stdin(Stdio::null())
        .output()
        .map_err(other)?;
    let said = String::from_utf8_lossy(&parsed.stderr);
    let said = said.trim();
    if !parsed.status.success() && !said.is_empty() {
        let message = format!("{repo}: the command cannot be run: {said}");
        return Err(Broken::Other(message));
    }
    let script = format!(
        "{}export JIRMUX_START={}; {command}",
        exports(env),
        shell_quote(&task.start)
    );
    let mut child = Command::new("zsh")
        .arg("-lc")
        .arg(script)
        .current_dir(&task.tree)
        .env("PATH", config::augmented_path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(other)?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(other)?;
    let ended = wait_group(&mut child, timeout, cancel, || {});
    // What it has left in the background: nobody could stop it later.
    kill_group(child.id() as i32);
    let status = ended.map_err(|e| match e {
        Unfinished::Cancelled => Broken::Stopped,
        Unfinished::Late => {
            let minutes = timeout.as_secs().div_ceil(60);
            Broken::Other(format!(
                "The command took more time in {repo} than it may: {minutes} min"
            ))
        }
    })?;
    let output = tail(&path).map_err(other)?;
    let broken = |what: &str| {
        let last = output.lines().last().unwrap_or(command);
        Err(Broken::Other(format!("{repo}: {what}: {last}")))
    };
    let killed = |signal: i32| broken(&format!("the command was killed (signal {signal})"));
    let outcome = match status.code() {
        // What it said is only in the log: nobody is shown it.
        Some(0) => return Ok(CommandRun::none(repo, CommandOutcome::Passed)),
        // As shells tell it.
        Some(126 | 127) => return broken("the command cannot be run"),
        // As a shell tells of a part of the command that was killed, up to SIGTERM.
        Some(code @ 129..=143) => return killed(code - 128),
        Some(code) => CommandOutcome::Failed { code },
        None => return killed(status.signal().unwrap_or_default()),
    };
    Ok(CommandRun {
        repo: repo.clone(),
        outcome,
        output,
    })
}

/// The end of the file, from the beginning of a line if one begins there.
fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let from = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut end = Vec::new();
    file.read_to_end(&mut end)?;
    let mut text = &end[..];
    if from > 0
        && let Some(at) = text.iter().position(|b| *b == b'\n')
        && at + 1 < text.len()
    {
        text = &text[at + 1..];
    }
    Ok(tidy_text(&String::from_utf8_lossy(text)).trim_end().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::agent::CancelReason;
    use crate::testing::gone;

    struct Fixture(tempfile::TempDir);

    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            std::fs::create_dir(tmp.path().join("tree")).unwrap();
            Fixture(tmp)
        }

        fn run_for(
            &self,
            command: &str,
            timeout: Duration,
            cancel: &Cancel,
        ) -> Result<CommandRun, Broken> {
            let task = Task {
                step: "lint".into(),
                repo: "api".into(),
                tree: self.0.path().join("tree"),
                start: "abc".into(),
                command: command.into(),
            };
            let env = BTreeMap::from([("MINE".to_string(), "it's".to_string())]);
            run(&task, &env, &self.0.path().join("out"), timeout, cancel)
        }

        fn run(&self, command: &str) -> Result<CommandRun, Broken> {
            self.run_for(command, Duration::from_secs(20), &Cancel::default())
        }
    }

    #[test]
    fn the_exit_code_is_the_verdict() {
        let f = Fixture::new();
        let ran = f
            .run("echo \"$MINE $JIRMUX_START\"; basename \"$PWD\"; exit 1")
            .unwrap();
        assert!(ran.output.ends_with("it's abc\ntree"), "{}", ran.output);
        let passed = CommandRun::none("api", CommandOutcome::Passed);
        for command in ["echo fine", "! false", "true && ! false; =true"] {
            assert_eq!(f.run(command), Ok(passed.clone()), "{command}");
        }
        let ran = f.run("echo out; echo err >&2; exit 3").unwrap();
        assert_eq!(ran.outcome, CommandOutcome::Failed { code: 3 });
        assert!(ran.output.ends_with("out\nerr"), "{}", ran.output);
    }

    #[test]
    fn what_does_not_run_is_no_verdict() {
        let f = Fixture::new();
        let said = |command: &str| match f.run(command) {
            Err(Broken::Other(e)) => e,
            other => panic!("{other:?}"),
        };
        let e = said("no-such-linter run");
        assert!(
            e.contains("cannot be run") && e.contains("no-such-linter"),
            "{e}"
        );
        assert!(said("echo \"$MINE").contains("cannot be run: zsh:1: unmatched"));
        assert!(said("true && (echo b").contains("cannot be run"));
        assert!(said("kill -9 $$").contains("signal 9"));
        assert!(said("sh -c 'kill -9 $$' && true").contains("signal 9"));
    }

    #[test]
    fn only_the_end_of_a_long_output_is_kept() {
        let ran = Fixture::new()
            .run("for i in {1..5000}; do echo \"line $i\"; done; exit 1")
            .unwrap();
        assert!(ran.output.len() <= TAIL as usize);
        assert!(ran.output.starts_with("line ") && ran.output.ends_with("line 5000"));
    }

    #[test]
    fn one_long_line_at_the_end_is_kept() {
        let ran = Fixture::new()
            .run("echo first; printf 'x%.0s' {1..20000}; echo; exit 1")
            .unwrap();
        assert!(ran.output.len() > 1000 && ran.output.ends_with("xxx"));
    }

    #[test]
    fn nothing_is_left_in_the_background() {
        let f = Fixture::new();
        f.run("sleep 60 & echo $! > ../pid").unwrap();
        let pid = std::fs::read_to_string(f.0.path().join("pid")).unwrap();
        assert!(gone(pid.trim().parse().unwrap()));
    }

    /// The command of the built-in scheme: an update of the linter may break it.
    #[test]
    #[ignore = "needs golangci-lint and go"]
    fn live_only_new_code_is_linted() {
        use crate::pipeline::scheme::{PipeKind, Scheme};
        use crate::testing::git;
        let scheme = Scheme::default_scheme();
        let PipeKind::Command { command, .. } = &scheme.step("lint").unwrap().kind else {
            panic!("no command");
        };
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path();
        let write = |name: &str, text: &str| std::fs::write(tree.join(name), text).unwrap();
        let unused = |name: &str| format!("package main\n\nfunc {name}() {{}}\n");
        git(tree, &["init", "-q"]);
        write("go.mod", "module example.com/a\n\ngo 1.24\n");
        write(".golangci.yml", "version: \"2\"\n");
        write("main.go", "package main\n\nfunc main() {}\n");
        write("old.go", &unused("oldOne"));
        let commit = |message: &str| {
            git(tree, &["add", "."]);
            git(tree, &["commit", "-q", "-m", message]);
        };
        commit("Start");
        let task = Task {
            step: "lint".into(),
            repo: "api".into(),
            tree: tree.into(),
            start: git(tree, &["rev-parse", "HEAD"]).trim().into(),
            command: command.clone(),
        };
        let lint = || {
            let out = tempfile::tempdir().unwrap();
            run(
                &task,
                &BTreeMap::new(),
                out.path(),
                TIMEOUT,
                &Cancel::default(),
            )
            .unwrap()
        };
        write("fine.go", "package main\n\nfunc init() {}\n");
        commit("Fine");
        let ran = lint();
        assert_eq!(ran.outcome, CommandOutcome::Passed, "{}", ran.output);
        write("new.go", &unused("newOne"));
        commit("Unused");
        let ran = lint();
        assert_eq!(ran.outcome, CommandOutcome::Failed { code: 1 });
        let output = ran.output;
        assert!(
            output.contains("newOne") && !output.contains("oldOne"),
            "{output}"
        );
    }

    #[test]
    fn nothing_goes_on_once_it_is_stopped() {
        let f = Fixture::new();
        let command = "sleep 60 & echo $! > ../pid; wait";
        let pid = || {
            let text = std::fs::read_to_string(f.0.path().join("pid")).unwrap();
            text.trim().parse::<i32>().unwrap()
        };
        let late = f.run_for(command, Duration::from_secs(1), &Cancel::default());
        assert!(matches!(late, Err(Broken::Other(e)) if e.contains("more time")));
        assert!(gone(pid()));
        let cancel = Cancel::default();
        cancel.cancel(CancelReason::User);
        let stopped = f.run_for("sleep 60", Duration::from_secs(20), &cancel);
        assert_eq!(stopped, Err(Broken::Stopped));
    }
}
