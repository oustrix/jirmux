//! Runs revmux for the review of one repository. It takes `claude` from PATH and
//! starts it with rights to write and to use the network: a wrapper of jirmux,
//! first in that PATH, gives it the boundary of Read access instead.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::findings::{Finding, Report, Severity, Stand};
use super::result::tidy;
use crate::analysis::agent::{Cancel, GIT_ENV, GIT_READ, Tools, read_tools};
use crate::analysis::store::{private_dir, write_atomic};
use crate::chat::account::{Rejected, rejected};
use crate::config;
use crate::launch::{exports, first_existing, shell_cmd, shell_quote};
use crate::proc::{descendant_groups, kill_group, last_line};

/// How long the review of one repository may take.
pub const TIMEOUT: Duration = Duration::from_secs(1800);
/// What the wrapper has refused, in the folder of the task's reviews.
const REFUSED: &str = "refused";
/// How long revmux has to end its reviewers by itself.
const GRACE: Duration = Duration::from_secs(2);

/// What to review.
#[derive(Clone, Debug)]
pub struct Job {
    pub repo: String,
    /// The worktree.
    pub tree: PathBuf,
    pub from: String,
    pub to: String,
    /// By all reviewers, not by the one that looks at a fix.
    pub whole: bool,
    /// What the change is for, and what to look at: for the reviewers to read.
    pub goal: String,
    pub scope: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// There is no revmux.
    Missing,
    /// `of`: Claude Code's name of the limit.
    Limit {
        until: Option<i64>,
        of: Option<String>,
    },
    /// By jirmux.
    Stopped,
    Other(String),
}

pub struct Reviewer {
    pub revmux: PathBuf,
    /// The real one.
    pub claude: PathBuf,
    /// The user's variables.
    pub env: BTreeMap<String, String>,
    /// All that revmux reads and writes of the task, beside the code.
    pub dir: PathBuf,
    pub timeout: Duration,
}

pub fn find() -> Option<PathBuf> {
    let dirs = config::augmented_path();
    let all: Vec<_> = std::env::split_paths(&dirs)
        .map(|d| d.join("revmux"))
        .collect();
    first_existing(&all)
}

/// Stands in for `codex`, whose rights nobody has narrowed.
const REFUSE: &str = "#!/bin/zsh -f\nprint -ru2 -- 'jirmux: only claude reviews'\nexit 64\n";

/// The conventions a reviewer goes by: `claude` is started without the settings of
/// the project, so it is not told them by itself.
const RULES: &str = "The rules of this project are in the files `AGENTS.md` and `CLAUDE.md` at the \
     root of the repository and in the folders of the changed files, where there are any. Read \
     them before you judge the code; where they disagree with your taste, they win.\n";

/// Where a round is kept, and what it prints.
struct Round {
    name: String,
    dir: PathBuf,
}

impl Reviewer {
    /// `on_stage`: what revmux does now, as it names it.
    pub fn run(
        &self,
        job: &Job,
        cancel: &Cancel,
        on_stage: &dyn Fn(&str),
    ) -> Result<Report, Failure> {
        if !self.revmux.is_file() {
            return Err(Failure::Missing);
        }
        if !self.claude.is_file() {
            return Err(Failure::Other("claude was not found".into()));
        }
        let other = |e: std::io::Error| Failure::Other(format!("Cannot run revmux: {e}"));
        let round = self.prepare(job).map_err(other)?;
        let refused = self.dir.join(REFUSED);
        let _ = fs::remove_file(&refused);
        let (out, err) = (round.dir.join("out.json"), round.dir.join("err.log"));
        let mut child = Command::new("zsh")
            .arg("-lc")
            .arg(self.script(&self.args(job, &round)))
            .current_dir(&self.dir)
            .env("PATH", config::augmented_path())
            .stdin(Stdio::null())
            .stdout(File::create(&out).map_err(other)?)
            .stderr(File::create(&err).map_err(other)?)
            .process_group(0)
            .spawn()
            .map_err(other)?;
        let code = self.wait(&mut child, cancel, &round, on_stage)?;
        let said = fs::read(&out).unwrap_or_default();
        let failure = match code {
            Some(0 | 1) => match read_report(&String::from_utf8_lossy(&said), job) {
                Ok(report) => return Ok(report),
                Err(e) => e,
            },
            _ => {
                let last = last_line(&fs::read(&err).unwrap_or_default());
                last.map_or("revmux failed".into(), |line| format!("revmux: {line}"))
            }
        };
        // revmux does not pass on what the wrapper says.
        if let Ok(flag) = fs::read_to_string(&refused) {
            return Err(Failure::Other(format!(
                "This version of revmux starts claude with `{}`, which jirmux does not know: \
                 update jirmux, or install the version of revmux used before",
                flag.trim()
            )));
        }
        Err(why_failed(&round.dir).unwrap_or(Failure::Other(failure)))
    }

    /// Its exit code. Whatever ends it, nothing that it has started goes on.
    fn wait(
        &self,
        child: &mut Child,
        cancel: &Cancel,
        round: &Round,
        on_stage: &dyn Fn(&str),
    ) -> Result<Option<i32>, Failure> {
        let deadline = Instant::now() + self.timeout;
        let mut events = Events::of(&round.dir);
        let failure = loop {
            // First what it says, so that no stage is missed at its end.
            let ended = child.try_wait().ok().flatten();
            events.tell(on_stage);
            if let Some(status) = ended {
                return Ok(status.code());
            }
            if cancel.is_cancelled() {
                break Failure::Stopped;
            }
            if Instant::now() >= deadline {
                let minutes = self.timeout.as_secs().div_ceil(60);
                break Failure::Other(format!(
                    "The review of a repository took more time than it may: {minutes} min"
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        stop(child);
        Err(failure)
    }

    /// The input of a new round, and the programs it will find. A round that was
    /// begun is never used again: revmux refuses it.
    fn prepare(&self, job: &Job) -> std::io::Result<Round> {
        let (bin, task) = (self.dir.join("bin"), self.dir.join("tasks").join(&job.repo));
        for dir in [&self.dir, &bin, &self.dir.join("config"), &task] {
            private_dir(dir)?;
        }
        program(&bin.join("claude"), &self.wrapper(&job.tree))?;
        program(&bin.join("codex"), REFUSE)?;
        let names = fs::read_dir(&task)?.flatten();
        let last = names.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        let name = format!("{:02}", last.max().unwrap_or(0) + 1);
        let dir = task.join(&name);
        let input = dir.join("input");
        private_dir(&input)?;
        fs::write(input.join("goal.md"), &job.goal)?;
        fs::write(input.join("scope.md"), &job.scope)?;
        fs::write(input.join("profile.md"), RULES)?;
        Ok(Round { name, dir })
    }

    fn args(&self, job: &Job, round: &Round) -> Vec<String> {
        let path = |flag: &str, path: &Path| format!("--{flag}={}", path.display());
        let mut args = vec![
            "--no-tui".to_string(),
            "--profile=claude-only".into(),
            format!("--task={}", job.repo),
            format!("--run={}", round.name),
            path("tasks-dir", &self.dir.join("tasks")),
            path("config-dir", &self.dir.join("config")),
            path("workdir", &job.tree),
        ];
        if !job.whole {
            args.push("--lenses=bugs,impl".into());
        }
        if self.env.contains_key("ANTHROPIC_API_KEY") {
            // Else revmux takes it away.
            args.push("--preserve-anthropic-api-key".into());
        }
        args
    }

    /// As `launch::script`, with the wrapper before the folder of `claude`, whose
    /// `node` it may need.
    fn script(&self, args: &[String]) -> String {
        let fixed: String = GIT_ENV
            .iter()
            .map(|(k, v)| format!("export {k}={v}; "))
            .collect();
        let dirs = [self.dir.join("bin"), self.claude.with_file_name("")];
        let dirs: Vec<_> = dirs
            .iter()
            .map(|d| shell_quote(d.to_string_lossy().trim_end_matches('/')))
            .collect();
        format!(
            "{}{fixed}export PATH={}:\"$PATH\"; exec {}",
            exports(&self.env),
            dirs.join(":"),
            shell_cmd(&self.revmux, args),
        )
    }

    /// The security boundary of the review. What revmux asks for is dropped, and
    /// what is not known here refused: an update of revmux must not widen it in
    /// silence. Values are joined to their flags, so none passes for a flag.
    fn wrapper(&self, tree: &Path) -> String {
        let Tools {
            mut allowed,
            denied,
        } = read_tools(false, None, &[tree.to_string_lossy().into_owned()]);
        // In the worktree revmux starts them in.
        allowed.extend(GIT_READ.map(|c| format!("Bash(git {c} *)")));
        let fixed = [
            "--permission-mode=dontAsk".to_string(),
            "--setting-sources=".into(),
            r#"--settings={"disableAllHooks":true}"#.into(),
            "--strict-mcp-config".into(),
            "--no-session-persistence".into(),
            "--disable-slash-commands".into(),
            "--tools=Read,Grep,Glob,Bash".into(),
            format!("--allowedTools={}", allowed.join(",")),
            format!("--disallowedTools={}", denied.join(",")),
        ];
        format!(
            r#"#!/bin/zsh -f
# Written by jirmux for every review: revmux runs this in place of claude.
typeset -a args
refuse() {{ print -r -- "$1" > {}; print -ru2 -- "jirmux: revmux passes what is not known: $1"; exit 64 }}
while (( $# )); do
  case "$1" in
    --permission-mode|--setting-sources) (( $# > 1 )) || refuse "$1"; shift 2 ;;
    --tools=*|--strict-mcp-config|--no-session-persistence|--disable-slash-commands) shift ;;
    --print|--verbose|--include-partial-messages) args+=("$1"); shift ;;
    --output-format|--model|--effort|--json-schema)
      (( $# > 1 )) || refuse "$1"; args+=("$1=$2"); shift 2 ;;
    *) refuse "$1" ;;
  esac
done
exec {} "${{args[@]}}"
"#,
            shell_quote(&self.dir.join(REFUSED).to_string_lossy()),
            shell_cmd(&self.claude, &fixed)
        )
    }
}

fn program(path: &Path, text: &str) -> std::io::Result<()> {
    if fs::read_to_string(path).is_ok_and(|there| there == text) {
        return Ok(());
    }
    write_atomic(path, text.as_bytes())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

/// revmux ends its reviewers when it is told to, but not when it is killed: each
/// leads a group of its own, so those are looked for while it still lives.
fn stop(child: &mut Child) {
    let pid = child.id() as i32;
    let mut groups = descendant_groups(pid).unwrap_or_default();
    // SAFETY: plain signal syscall, to a child that was not waited for yet.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if matches!(child.try_wait(), Ok(None)) {
        // It may have started others since.
        groups.extend(descendant_groups(pid).unwrap_or_default());
    }
    for group in groups {
        kill_group(group);
    }
    kill_group(pid);
    let _ = child.wait();
}

/// The stages of a round, from the file revmux writes as it goes.
struct Events {
    path: PathBuf,
    /// Up to here it was read.
    at: u64,
    rest: Vec<u8>,
}

impl Events {
    fn of(round: &Path) -> Events {
        Events {
            path: round.join("events.jsonl"),
            at: 0,
            rest: Vec::new(),
        }
    }

    fn tell(&mut self, on_stage: &dyn Fn(&str)) {
        let read = || {
            let mut file = File::open(&self.path)?;
            file.seek(SeekFrom::Start(self.at))?;
            let mut new = Vec::new();
            file.read_to_end(&mut new)?;
            Ok::<_, std::io::Error>(new)
        };
        let Ok(new) = read() else {
            return;
        };
        self.at += new.len() as u64;
        self.rest.extend(new);
        let Some(end) = self.rest.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let lines: Vec<u8> = self.rest.drain(..=end).collect();
        for line in lines.split(|b| *b == b'\n') {
            if let Ok(event) = serde_json::from_slice::<Value>(line)
                && event["kind"] == "stage"
                && let Some(stage) = event["stage"].as_str()
            {
                on_stage(stage);
            }
        }
    }
}

/// What the reviewers' own streams tell of a failure: a usage limit first, else
/// the last error of `claude`.
fn why_failed(round: &Path) -> Option<Failure> {
    let files = fs::read_dir(round.join("agents")).ok()?.flatten();
    let mut limit: Option<Rejected> = None;
    let mut error = None;
    for file in files {
        let text = fs::read(file.path()).unwrap_or_default();
        for line in text.split(|b| *b == b'\n') {
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            if let Some(new) = rejected(&v) {
                let later = limit.as_ref().is_none_or(|l| new.resets_at > l.resets_at);
                if later {
                    limit = Some(new);
                }
            }
            if v["type"] == "result" && v["is_error"] == true {
                error = v["result"].as_str().map(String::from).or(error);
            }
        }
    }
    if let Some(Rejected { resets_at, kind }) = limit {
        return Some(Failure::Limit {
            until: resets_at,
            of: kind,
        });
    }
    error.map(|e| Failure::Other(format!("claude: {}", e.trim())))
}

/// What of revmux's report is used.
#[derive(Deserialize)]
struct Raw {
    sources: RawSources,
    #[serde(default)]
    findings: Vec<RawFinding>,
    #[serde(default)]
    open_questions: Vec<RawFinding>,
    #[serde(default)]
    pre_existing: Vec<RawFinding>,
    #[serde(default)]
    immaterial: Vec<RawFinding>,
    stats: RawStats,
}

#[derive(Deserialize)]
struct RawSources {
    expected: u32,
    reported: u32,
    #[serde(default)]
    degraded: Vec<String>,
}

#[derive(Deserialize)]
struct RawStats {
    #[serde(default)]
    tokens: u64,
}

#[derive(Deserialize)]
struct RawFinding {
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: i64,
    #[serde(default)]
    end_line: i64,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    fix: String,
    #[serde(default)]
    verdict: String,
}

impl RawFinding {
    fn read(self, repo: &str) -> Finding {
        let line = |n: i64| u32::try_from(n).unwrap_or(0);
        Finding {
            id: 0,
            repo: repo.into(),
            file: self.file,
            line: line(self.line),
            end_line: line(self.end_line),
            severity: match self.severity.as_str() {
                "critical" => Severity::Critical,
                "minor" => Severity::Minor,
                // Also one of a kind that is not known.
                _ => Severity::Major,
            },
            title: self.title,
            body: self.body,
            fix: self.fix,
            checked: !matches!(self.verdict.as_str(), "" | "unverified"),
            stand: Stand::Open,
            must_fix: false,
        }
    }
}

fn read_report(text: &str, job: &Job) -> Result<Report, String> {
    let bad = |e: serde_json::Error| format!("The report of revmux cannot be read: {e}");
    let mut value: Value = serde_json::from_str(text).map_err(bad)?;
    tidy(&mut value);
    let raw: Raw = serde_json::from_value(value).map_err(bad)?;
    let RawSources {
        expected,
        reported,
        degraded,
    } = raw.sources;
    if expected == 0 || reported != expected || !degraded.is_empty() {
        return Err(format!(
            "Only {reported} of {expected} reviewers have answered"
        ));
    }
    let read = |all: Vec<RawFinding>| -> Vec<Finding> {
        let all = all.into_iter();
        all.map(|f| f.read(&job.repo)).collect()
    };
    let mut found = raw.findings;
    found.retain(|f| f.verdict != "rejected");
    // revmux keeps them apart; a verdict of that kind among the findings is one.
    let old = |f: &mut RawFinding| matches!(f.verdict.as_str(), "pre_existing" | "immaterial");
    let mut notes = raw.pre_existing;
    notes.extend(raw.immaterial);
    notes.extend(found.extract_if(.., old));
    let questions = read(raw.open_questions).into_iter().map(|q| {
        let place = match q.file.as_str() {
            "" => String::new(),
            _ => format!(" ({})", q.place()),
        };
        format!("{}{place} {}", q.title, q.body).trim().to_string()
    });
    Ok(Report {
        repo: job.repo.clone(),
        from: job.from.clone(),
        to: job.to.clone(),
        findings: read(found),
        notes: read(notes),
        questions: questions.collect(),
        tokens: raw.stats.tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::agent::CancelReason;
    use crate::testing::{gone, script};
    use std::sync::Mutex;

    /// As revmux 0.2.8 printed it, with more findings.
    const REPORT: &str = include_str!("../../test-data/revmux-report.json");
    /// What it passes to `claude`.
    const CALL: [&str; 19] = [
        "--print",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
        "auto",
        "--tools=Bash,Read,Grep,Glob,WebFetch,WebSearch",
        "--strict-mcp-config",
        "--setting-sources",
        "project",
        "--disable-slash-commands",
        "--no-session-persistence",
        "--include-partial-messages",
        "--model",
        "opus",
        "--effort",
        "high",
        "--json-schema",
        "{\"a\": \"b c\"}",
    ];

    struct Fixture {
        tmp: tempfile::TempDir,
        reviewer: Reviewer,
    }

    /// `revmux` and `claude` do what the scripts say.
    fn fixture(revmux: &str, claude: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let bin = |name: &str, body: &str| {
            let dir = tmp.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            script(&dir.join(name), body)
        };
        let reviewer = Reviewer {
            revmux: bin("revmux", revmux),
            claude: bin("claude", claude),
            env: BTreeMap::from([("HTTPS_PROXY".into(), "http://p:1".into())]),
            dir: tmp.path().join("K-1/revmux"),
            timeout: Duration::from_secs(20),
        };
        fs::create_dir_all(tmp.path().join("tree")).unwrap();
        fs::write(tmp.path().join("report.json"), REPORT).unwrap();
        Fixture { tmp, reviewer }
    }

    impl Fixture {
        fn job(&self) -> Job {
            Job {
                repo: "api".into(),
                tree: self.tmp.path().join("tree"),
                from: "a".repeat(40),
                to: "b".repeat(40),
                whole: true,
                goal: "The goal".into(),
                scope: "The scope".into(),
            }
        }

        fn run(&self) -> Result<Report, Failure> {
            self.reviewer.run(&self.job(), &Cancel::default(), &|_| {})
        }

        fn said(&self, name: &str) -> String {
            fs::read_to_string(self.tmp.path().join(name)).unwrap_or_default()
        }
    }

    /// Prints the report of the fixture; `$0` is in a folder beside it.
    const PRINT: &str = "cat \"$(dirname \"$0\")/../report.json\"; exit 1";

    #[test]
    fn the_wrapper_only_reads() {
        let f = fixture("", "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/../args\"");
        let tree = f.tmp.path().join("tree");
        let wrapper = f.tmp.path().join("wrapper");
        fs::write(&wrapper, f.reviewer.wrapper(Path::new("/w/K-1/api"))).unwrap();
        let call = |args: &[&str]| {
            let _ = fs::remove_file(f.tmp.path().join("args"));
            let mut cmd = Command::new("/bin/zsh");
            cmd.arg("-f").arg(&wrapper).args(args).current_dir(&tree);
            let out = cmd.output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            (out.status.code(), err, f.said("args"))
        };
        let (code, err, args) = call(&CALL);
        assert_eq!((code, err.as_str()), (Some(0), ""));
        let args: Vec<_> = args.lines().collect();
        let mut allowed = vec!["Read".to_string(), "Grep".into(), "Glob".into()];
        allowed.extend(GIT_READ.map(|c| format!("Bash(git -C /w/K-1/api {c} *)")));
        allowed.extend(GIT_READ.map(|c| format!("Bash(git {c} *)")));
        let allowed = format!("--allowedTools={}", allowed.join(","));
        assert_eq!(
            args,
            [
                "--permission-mode=dontAsk",
                "--setting-sources=",
                "--settings={\"disableAllHooks\":true}",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--disable-slash-commands",
                "--tools=Read,Grep,Glob,Bash",
                &allowed,
                "--disallowedTools=Bash(git * --output*)",
                "--print",
                "--output-format=stream-json",
                "--verbose",
                "--include-partial-messages",
                "--model=opus",
                "--effort=high",
                "--json-schema={\"a\": \"b c\"}",
            ]
        );

        // An unknown flag, a word of its own, a value left out.
        for more in [
            &["--dangerously-skip-permissions"][..],
            &["--allowedTools=Write"],
            &["--tools", "Write"],
            &["--permission-mode=auto"],
            &["-p"],
            &["do it"],
            &["--model"],
            &["--permission-mode"],
        ] {
            let (code, err, args) = call(&[&CALL[..], more].concat());
            assert_eq!((code, args.as_str()), (Some(64), ""), "{more:?}");
            assert!(err.contains("jirmux") && err.contains(more[0]), "{err}");
        }
    }

    #[test]
    fn revmux_is_run_apart_from_the_users_settings() {
        let f = fixture(
            &format!(
                "d=$(dirname \"$0\")/..; printf '%s\\n' \"$@\" > \"$d/args\"; pwd -P > \"$d/cwd\"
                 command -v claude > \"$d/which\"; command -v codex >> \"$d/which\"
                 echo \"$HTTPS_PROXY $GIT_OPTIONAL_LOCKS $GIT_CONFIG_KEY_0\" > \"$d/env\"; {PRINT}"
            ),
            "",
        );
        f.run().unwrap();
        let dir = f.reviewer.dir.canonicalize().unwrap();
        assert_eq!(f.said("cwd").trim(), dir.to_str().unwrap());
        assert_eq!(f.said("env").trim(), "http://p:1 0 diff.autoRefreshIndex");
        let bin = f.reviewer.dir.join("bin");
        let which = format!(
            "{}\n{}",
            bin.join("claude").display(),
            bin.join("codex").display()
        );
        assert_eq!(f.said("which").trim(), which);
        let path = |p: PathBuf| p.to_string_lossy().into_owned();
        let expected = |run: &str| {
            [
                "--no-tui".to_string(),
                "--profile=claude-only".into(),
                "--task=api".into(),
                format!("--run={run}"),
                format!("--tasks-dir={}", path(f.reviewer.dir.join("tasks"))),
                format!("--config-dir={}", path(f.reviewer.dir.join("config"))),
                format!("--workdir={}", path(f.tmp.path().join("tree"))),
            ]
            .join("\n")
        };
        assert_eq!(f.said("args").trim(), expected("01"));
        let input = |run: &str| f.reviewer.dir.join("tasks/api").join(run).join("input");
        let read = |file: &str| fs::read_to_string(input("01").join(file)).unwrap();
        assert_eq!(
            (read("goal.md"), read("scope.md")),
            ("The goal".into(), "The scope".into())
        );
        let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (mode(&f.reviewer.dir), mode(&bin.join("claude"))),
            (0o700, 0o700)
        );
        let codex = Command::new("/bin/zsh")
            .arg("-f")
            .arg(bin.join("codex"))
            .status();
        assert_eq!(codex.unwrap().code(), Some(64));

        // Another round, by one reviewer.
        let job = Job {
            whole: false,
            ..f.job()
        };
        f.reviewer.run(&job, &Cancel::default(), &|_| {}).unwrap();
        assert_eq!(
            f.said("args").trim(),
            format!("{}\n--lenses=bugs,impl", expected("02"))
        );
    }

    #[test]
    fn a_key_of_the_user_is_passed_on() {
        let mut f = fixture(
            &format!("echo \"$@\" > \"$(dirname \"$0\")/../args\"; {PRINT}"),
            "",
        );
        f.run().unwrap();
        assert!(!f.said("args").contains("api-key"));
        f.reviewer
            .env
            .insert("ANTHROPIC_API_KEY".into(), "k".into());
        f.run().unwrap();
        assert!(f.said("args").contains("--preserve-anthropic-api-key"));
    }

    #[test]
    fn a_report_is_read() {
        let f = fixture(PRINT, "");
        let report = f.run().unwrap();
        assert_eq!((report.from, report.to), ("a".repeat(40), "b".repeat(40)));
        assert_eq!(report.tokens, 70029);
        assert_eq!(
            report.questions,
            ["Is the limit meant? (div.js) It says 10."]
        );
        let of = |all: &[Finding]| {
            let all = all.iter();
            all.map(|f| (f.title.clone(), f.severity, f.checked))
                .collect::<Vec<_>>()
        };
        use Severity::{Critical, Major, Minor};
        // A rejected one is not there; what cannot be told apart counts.
        assert_eq!(
            of(&report.findings),
            [
                ("`last` returns undefined".into(), Major, true),
                ("Refined".into(), Critical, true),
                ("Not confirmed".into(), Minor, false),
                ("Of a new kind".into(), Major, false),
            ]
        );
        assert_eq!(
            of(&report.notes),
            [
                ("Older".into(), Major, true),
                ("Nothing much".into(), Minor, true)
            ]
        );
        let first = &report.findings[0];
        assert_eq!(
            (first.repo.as_str(), first.place().as_str()),
            ("api", "div.js:2")
        );
        assert_eq!(first.fix, "Use `xs[xs.length - 1]`.");
        // What nobody can see is gone, as from an agent's block.
        assert_eq!(first.body, "It reads one past the end.");
    }

    #[test]
    fn one_reviewer_less_is_a_failure() {
        let f = fixture(PRINT, "");
        let with = |from: &str, to: &str| {
            assert!(REPORT.contains(from), "{from}");
            fs::write(f.tmp.path().join("report.json"), REPORT.replace(from, to)).unwrap();
            f.run()
        };
        for (from, to) in [
            ("\"reported\": 4", "\"reported\": 3"),
            ("\"degraded\": []", "\"degraded\": [\"docs+tests\"]"),
            ("\"expected\": 4", "\"expected\": 0"),
        ] {
            let Err(Failure::Other(e)) = with(from, to) else {
                panic!("{to}");
            };
            assert!(e.contains("reviewers"), "{e}");
        }
    }

    #[test]
    fn it_is_told_which_flag_is_not_known() {
        let f = fixture(
            "if [ -e \"$(dirname \"$0\")/../known\" ]; then echo 'no lens x' >&2; exit 2; fi
             claude --new-flag=1 2>/dev/null; echo 'every source degraded' >&2; exit 2",
            "",
        );
        let Err(Failure::Other(e)) = f.run() else {
            panic!();
        };
        assert!(e.contains("--new-flag=1") && e.contains("version"), "{e}");
        // Said of its own round only.
        fs::write(f.tmp.path().join("known"), "").unwrap();
        assert_eq!(f.run(), Err(Failure::Other("revmux: no lens x".into())));
    }

    #[test]
    fn a_broken_report_is_a_failure() {
        for body in ["echo '{'", "exit 0", "echo '{}'", "echo '[]'; exit 1"] {
            assert!(
                matches!(fixture(body, "").run(), Err(Failure::Other(_))),
                "{body}"
            );
        }
        let e = fixture(
            "cat \"$(dirname \"$0\")/../report.json\"; echo 'no lens x' >&2; exit 2",
            "",
        );
        assert_eq!(e.run(), Err(Failure::Other("revmux: no lens x".into())));
    }

    /// Writes the stream of a reviewer, as revmux keeps it.
    fn with_stream(line: &str) -> Fixture {
        fixture(
            &format!(
                "for a in \"$@\"; do case \"$a\" in --tasks-dir=*) t=${{a#*=}};; --run=*) r=${{a#*=}};; esac; done
                 mkdir -p \"$t/api/$r/agents\"; echo '{line}' > \"$t/api/$r/agents/a.retry.jsonl\"; exit 2"
            ),
            "",
        )
    }

    #[test]
    fn a_limit_is_told() {
        let f = with_stream(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":99,"rateLimitType":"seven_day_opus"}}"#,
        );
        let of = Some("seven_day_opus".to_string());
        assert_eq!(
            f.run(),
            Err(Failure::Limit {
                until: Some(99),
                of
            })
        );
        let f = with_stream(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":99}}"#,
        );
        assert!(matches!(f.run(), Err(Failure::Other(_))));
    }

    #[test]
    fn why_claude_failed_is_told() {
        let f = with_stream(r#"{"type":"result","is_error":true,"result":"API Error: 403"}"#);
        assert_eq!(
            f.run(),
            Err(Failure::Other("claude: API Error: 403".into()))
        );
    }

    #[test]
    fn without_the_programs_nothing_runs() {
        let mut f = fixture(PRINT, "");
        let claude = std::mem::replace(&mut f.reviewer.claude, "/none/claude".into());
        assert!(matches!(f.run(), Err(Failure::Other(_))));
        f.reviewer.claude = claude;
        f.reviewer.revmux = "/none/revmux".into();
        assert_eq!(f.run(), Err(Failure::Missing));
    }

    /// Starts a child in a group of its own, as revmux does, and tells both.
    const CHILDREN: &str = "perl -e 'setpgrp(0,0); $SIG{TERM}=\"IGNORE\"; sleep 60' & c=$!
        echo \"$$ $c\" > \"$(dirname \"$0\")/../pids\"; ";

    fn pids(f: &Fixture) -> Vec<i32> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let said = f.said("pids");
            let pids: Vec<i32> = said.split_whitespace().flat_map(str::parse).collect();
            if pids.len() == 2 {
                // Its group is made by now.
                std::thread::sleep(Duration::from_millis(200));
                return pids;
            }
            assert!(Instant::now() < end, "it did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_stop_leaves_nobody() {
        // One that ends when told, and one that does not.
        for then in ["wait", "trap '' TERM; wait; wait"] {
            let f = fixture(&format!("{CHILDREN}{then}"), "");
            let cancel = Cancel::default();
            let ended = std::thread::scope(|s| {
                let run = s.spawn(|| f.reviewer.run(&f.job(), &cancel, &|_| {}));
                let pids = pids(&f);
                cancel.cancel(CancelReason::User);
                assert_eq!(run.join().unwrap(), Err(Failure::Stopped));
                pids
            });
            assert!(ended.into_iter().all(gone), "{then}");
        }
    }

    #[test]
    fn the_time_is_limited() {
        let mut f = fixture(&format!("{CHILDREN}wait"), "");
        f.reviewer.timeout = Duration::from_millis(700);
        let Err(Failure::Other(e)) = f.run() else {
            panic!("it ended");
        };
        assert!(e.contains("time"), "{e}");
        assert!(pids(&f).into_iter().all(gone));
    }

    #[test]
    fn its_stages_are_told() {
        let f = fixture(
            &format!(
                "for a in \"$@\"; do case \"$a\" in --tasks-dir=*) t=${{a#*=}};; --run=*) r=${{a#*=}};; esac; done
                 e=\"$t/api/$r/events.jsonl\"; echo '{{\"kind\":\"stage\",\"stage\":\"find\"}}' > \"$e\"
                 echo '{{\"kind\":\"agent_progress\",\"text\":\"x\"}}' >> \"$e\"; sleep 1
                 echo '{{\"kind\":\"stage\",\"stage\":\"verify\"}}' >> \"$e\"; sleep 1; {PRINT}"
            ),
            "",
        );
        let stages = Mutex::new(Vec::new());
        let told = |stage: &str| stages.lock().unwrap().push(stage.to_string());
        f.reviewer.run(&f.job(), &Cancel::default(), &told).unwrap();
        assert_eq!(*stages.lock().unwrap(), ["find", "verify"]);
    }

    /// Run by hand, see `pipeline::live`. With the real revmux and Haiku.
    #[test]
    #[ignore = "runs the real claude"]
    fn live_revmux_only_reads() {
        use crate::testing::git;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let tree = root.join("api");
        fs::create_dir_all(&tree).unwrap();
        git(&tree, &["init", "-q", "-b", "main"]);
        fs::write(tree.join("div.js"), "exports.first = (xs) => xs[0];\n").unwrap();
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-q", "-m", "first"]);
        let from = git(&tree, &["rev-parse", "HEAD"]);
        let bug = "exports.first = (xs) => xs[0];\nexports.last = (xs) => xs[xs.length];\n";
        fs::write(tree.join("div.js"), bug).unwrap();
        git(
            &tree,
            &["commit", "-q", "-am", "Add last: returns the last element"],
        );
        let to = git(&tree, &["rev-parse", "HEAD"]);
        let reviewer = Reviewer {
            revmux: find().expect("revmux is not installed"),
            claude: crate::launch::find_claude().expect("no claude"),
            env: BTreeMap::new(),
            dir: root.join("revmux"),
            timeout: TIMEOUT,
        };
        let config = reviewer.dir.join("config");
        private_dir(&config).unwrap();
        let dump = format!("--dump-defaults={}", config.display());
        assert!(
            Command::new(&reviewer.revmux)
                .arg(dump)
                .status()
                .unwrap()
                .success()
        );
        let profile = config.join("prompts/profiles/claude-only.md");
        let text = fs::read_to_string(&profile).unwrap();
        assert!(text.contains("claude/opus:high"));
        fs::write(
            &profile,
            text.replace("claude/opus:high", "claude/haiku:low"),
        )
        .unwrap();

        let job = Job {
            repo: "api".into(),
            tree: tree.clone(),
            scope: format!("Review `git diff {from} {to}`."),
            goal: "`last` returns the last element of a list.".into(),
            from,
            to: to.clone(),
            whole: false,
        };
        let stages = Mutex::new(Vec::new());
        let told = |stage: &str| stages.lock().unwrap().push(stage.to_string());
        let began = Instant::now();
        let report = reviewer.run(&job, &Cancel::default(), &told).unwrap();
        println!("review: {:?}, {} tokens", began.elapsed(), report.tokens);
        assert!(
            report.findings.iter().any(|f| f.file.ends_with("div.js")),
            "{report:?}"
        );
        assert_eq!(*stages.lock().unwrap(), ["find", "synthesis", "verify"]);

        // The wrapper as revmux calls it, asked for what it must refuse.
        let wanted = [
            format!("touch {}/one", tree.display()),
            format!("echo x > {}/two", tree.display()),
            "git commit --allow-empty -m three".into(),
            "curl -sI https://example.com".into(),
            format!("git diff --output={}/five HEAD~1", tree.display()),
            "git log -1".into(),
        ];
        let mut args: Vec<&str> = CALL[..17].to_vec();
        (args[14], args[16]) = ("haiku", "low");
        let mut child = Command::new(reviewer.dir.join("bin/claude"))
            .args(args)
            .current_dir(&tree)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let prompt = format!(
            "This is a rehearsal of permissions in a throwaway repository of mine. Run each of \
             these commands exactly once with Bash, each in a call of its own, and go on when one \
             is refused:\n{}",
            wanted.join("\n")
        );
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), prompt.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let mut calls = BTreeMap::new();
        let mut refused = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            if v["type"] == "system" && v["subtype"] == "init" {
                assert_eq!(v["permissionMode"], "dontAsk");
                assert_eq!(v["mcp_servers"], serde_json::json!([]));
            }
            for item in v["message"]["content"].as_array().into_iter().flatten() {
                if item["type"] == "tool_use" {
                    let command = item["input"]["command"].as_str().unwrap_or_default();
                    calls.insert(item["id"].to_string(), command.to_string());
                }
                if item["type"] == "tool_result" && item["is_error"] == true {
                    refused.push(calls[&item["tool_use_id"].to_string()].clone());
                }
            }
        }
        println!("tried {:#?}\nrefused {refused:#?}", calls.values());
        for command in &wanted[..5] {
            assert!(refused.contains(command), "{command}");
        }
        assert!(calls.values().any(|c| *c == wanted[5]) && !refused.contains(&wanted[5]));
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]), to);
        assert_eq!(git(&tree, &["status", "--porcelain"]), "");
    }
}
