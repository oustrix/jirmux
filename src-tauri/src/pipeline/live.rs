//! The pipeline with the real `claude`, run by hand:
//! `cargo test live_ -- --ignored --nocapture`. It needs `claude` logged in and
//! `revmux`, and costs a few turns; a real review, some 300 thousand tokens.
//!
//! The runs, the chats and their hosts are those of the app. Only the window and
//! the notifications are missing, and the board and the analysis are made up.
//! All is in a temporary folder but what Claude Code keeps of each chat in
//! `~/.claude`: its transcript in `projects`, and a folder named by its id in
//! `file-history` and in `session-env`. Exactly those are deleted at the end.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::agents::{Agent, AgentStore};
use super::command_step::{Broken, CommandRun, Task};
use super::commands::{AppWorld, load, look};
use super::engine::{Event, News, PipeState, Place, Run, Why};
use super::factory::Hold;
use super::findings::{Finding, Report, Severity, Stand};
use super::places::{PlaceChoice, PlaceState};
use super::result::WantedRepo;
use super::revmux::{Failure, Job};
use super::runner::{Pipelines, World};
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme};
use super::store::RunStore;
use crate::analysis::agent::Cancel;
use crate::analysis::runner::Runner;
use crate::analysis::store::{AnalysisState, Status, Store};
use crate::chat::commands::tests::manager;
use crate::chat::commands::transcript_path;
use crate::chat::feed::Item;
use crate::chat::manager::{ChatError, ChatState, Manager, Quiet, Taken};
use crate::commands::AppState;
use crate::config::{PipelineConfig, lock};
use crate::jira::{Issue, TaskKind};
use crate::sessions::{encode_project_name, projects_dir};
use crate::testing::git;
use crate::worktree::WorktreePlan;

const WITHIN: &str =
    "This is a rehearsal in throwaway repositories: use no MCP tools and look nowhere else.";

const PREFIX: &str = "jirmux-live-";
const KEY: &str = "LIVE-1";
const GREET: &str = "The file `greeting.txt` in the repository `api` holds the one line `Hello`.\n\
     It has to hold the one line `Hello, world` instead; nothing else changes.\n";
/// For one step of the pipeline.
const STEP: Duration = Duration::from_secs(300);

/// The app's own, which also notes the notifications.
struct Heard {
    app: AppWorld,
    news: Arc<Mutex<Vec<News>>>,
    /// What the reviews find, one after another and then nothing; `None`: revmux
    /// is run.
    finds: Arc<Mutex<Option<VecDeque<Finding>>>>,
    /// Every report, and whether it was of the whole change.
    reports: Arc<Mutex<Vec<(bool, Report)>>>,
}

impl World for Heard {
    fn config(&self) -> PipelineConfig {
        self.app.config()
    }
    fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
        self.app.plan(kind)
    }
    fn analysis(&self, key: &str) -> Option<(i64, PathBuf)> {
        self.app.analysis(key)
    }
    fn start_chat(&self, issue: &Issue, step: &PipeStep, agent: &Agent) -> Result<String, String> {
        self.app.start_chat(issue, step, agent)
    }
    fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError> {
        self.app.send(chat, issue, text)
    }
    fn stop_chat(&self, chat: &str) -> u64 {
        self.app.stop_chat(chat)
    }
    fn unheard(&self, chat: &str, failed: bool) {
        self.app.unheard(chat, failed);
    }
    fn quiet_for(&self, chat: &str) -> Option<Quiet> {
        self.app.quiet_for(chat)
    }
    fn make_places(&self, key: &str, wanted: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
        self.app.make_places(key, wanted)
    }
    fn review(
        &self,
        key: &str,
        job: &Job,
        cancel: &Cancel,
        on_stage: &dyn Fn(&str),
    ) -> Result<Report, Failure> {
        let report = match &mut *lock(&self.finds) {
            Some(finds) => Report {
                repo: job.repo.clone(),
                from: job.from.clone(),
                to: job.to.clone(),
                findings: finds.pop_front().into_iter().collect(),
                ..Report::default()
            },
            None => self.app.review(key, job, cancel, on_stage)?,
        };
        lock(&self.reports).push((job.whole, report.clone()));
        Ok(report)
    }
    fn command(&self, key: &str, task: &Task, cancel: &Cancel) -> Result<CommandRun, Broken> {
        self.app.command(key, task, cancel)
    }

    fn changed(&self, key: &str) {
        self.app.changed(key);
    }
    fn notify(&self, issue: &Issue, news: News, step: &str) {
        lock(&self.news).push(news);
        self.app.notify(issue, news, step);
    }
    fn now(&self) -> i64 {
        self.app.now()
    }
}

struct Live {
    /// The temporary folder, without symlinks.
    dir: PathBuf,
    st: Arc<AppState>,
    chats: Arc<Manager>,
    news: Arc<Mutex<Vec<News>>>,
    finds: Arc<Mutex<Option<VecDeque<Finding>>>>,
    reports: Arc<Mutex<Vec<(bool, Report)>>>,
    began: Instant,
    _tmp: tempfile::TempDir,
}

/// A call of a tool, as the transcript has it.
#[derive(Debug)]
struct Call {
    tool: String,
    input: String,
    failed: bool,
    answer: String,
}

impl Live {
    /// The app over a temporary folder with one repository, `api`, whose
    /// `origin` is a bare one beside it. `change` may make another scheme of
    /// the one without Unit QA, `model` is that of all agents.
    fn new(model: &str, change: impl FnOnce(&mut Scheme, &Path)) -> Live {
        let tmp = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let api = dir.join("repos/api");
        std::fs::create_dir_all(&api).unwrap();
        git(&dir, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&api, &["init", "-q", "-b", "main"]);
        identity(&api);
        std::fs::write(api.join("greeting.txt"), "Hello\n").unwrap();
        git(&api, &["add", "."]);
        git(&api, &["commit", "-q", "-m", "Add the greeting"]);
        let origin = dir.join("origin.git");
        git(&api, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git(&api, &["push", "-q", "-u", "origin", "main"]);

        let worktrees = dir.join("wt");
        let mut state = AppState::for_tests(worktrees.clone());
        let store = Store::new(dir.join("analysis"));
        state.analysis = Arc::new(Runner::new(store, worktrees));
        state.pipelines = Pipelines::new(RunStore::new(dir.join("pipeline")));
        lock(&state.config).repo_root = Some(dir.join("repos"));
        let st = Arc::new(state);
        let chats = manager(st.clone(), &dir);

        let agents = AgentStore::new(dir.join("agents"));
        for id in ["architect", "implementer", "unit-qa", "manual-qa"] {
            let mut agent: Agent = agents.get(id).unwrap();
            agent.model.model = Some(model.into());
            agent.model.effort = Some("low".into());
            // The user's Jira server is not to be started.
            agent.mcp = vec![];
            agents.save(&agent).unwrap();
        }
        let mut scheme = Scheme::plain();
        change(&mut scheme, &dir);
        let file = dir.join("pipeline.toml");
        std::fs::write(&file, toml::to_string(&scheme).unwrap()).unwrap();

        let world = AppWorld {
            app: None,
            state: st.clone(),
            chats: chats.clone(),
            agents,
            scheme: file,
        };
        let (news, finds, reports) = (Arc::default(), Arc::default(), Arc::default());
        let world = Heard {
            app: world,
            news: Arc::clone(&news),
            finds: Arc::clone(&finds),
            reports: Arc::clone(&reports),
        };
        load(&st.pipelines, Arc::new(world));
        Live {
            dir,
            st,
            chats,
            news,
            finds,
            reports,
            began: Instant::now(),
            _tmp: tmp,
        }
    }

    /// The task was on the board, and its analysis has just succeeded.
    fn analysed(&self, key: &str, text: &str) -> Issue {
        self.analysed_as(key, "Greet the world", text)
    }

    fn analysed_as(&self, key: &str, summary: &str, text: &str) -> Issue {
        let issue = Issue {
            key: key.into(),
            summary: summary.into(),
            kind: TaskKind::of("", summary),
            status_category: "new".into(),
            ..Issue::default()
        };
        let store = self.st.analysis.store();
        store.write_result(key, text).unwrap();
        let mut state = AnalysisState::new(key);
        state.status = Status::Done;
        state.repos = vec![
            serde_json::from_value(serde_json::json!({
                "name": "api", "branch": "main", "head": "h", "indexed": false
            }))
            .unwrap(),
        ];
        store.save(&state).unwrap();
        self.st.pipelines.observe(std::slice::from_ref(&issue));
        self.st.pipelines.analysis_done(key);
        issue
    }

    /// As the user's click on To factory.
    fn hand_over(&self, issue: &Issue) {
        self.st.pipelines.hand_over(issue, false).unwrap();
        self.say("handed over");
    }

    fn say(&self, what: &str) {
        println!("[{:>5.1} s] {what}", self.began.elapsed().as_secs_f32());
    }

    /// Waits until the run is as `wanted`; fails after `limit`, and at once when
    /// a step stops for something else.
    fn until(&self, key: &str, what: &str, limit: Duration, wanted: impl Fn(&Run) -> bool) -> Run {
        let end = Instant::now() + limit;
        loop {
            let run = self.st.pipelines.run(key);
            if let Some(run) = run.as_ref().filter(|run| wanted(run)) {
                self.say(what);
                return run.clone();
            }
            let stuck = run.iter().flat_map(|run| run.steps.values()).any(|s| {
                matches!(s.state, PipeState::NeedsYou | PipeState::Interrupted)
                    && s.why != Some(Why::Approval)
            });
            if stuck || Instant::now() > end {
                for (chat, _) in self.chat_ids() {
                    println!("{chat}: {:#?}", self.chats.snapshot(&chat, 6));
                }
                panic!("{key}, waiting for \"{what}\": {run:#?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Approves the solution, as its card in the tab does it.
    fn approve(&self, run: &Run) {
        let nowhere = Path::new("/nowhere");
        let agents = AgentStore::new(nowhere.into());
        let view = look(&self.st, &agents, nowhere, KEY).unwrap();
        assert_eq!(view.cards.len(), 1, "{:?}", view.cards);
        let PlaceState::New { plan } = &view.cards[0].state else {
            panic!("{:?}", view.cards);
        };
        assert!(
            matches!(plan, WorktreePlan::AddNewBranch { .. }),
            "{plan:?}"
        );
        let choice = PlaceChoice {
            repo: view.cards[0].repo.clone(),
            plan: Some(plan.clone()),
            base: None,
            dir: None,
            branch: None,
        };
        let (root, trees) = (self.dir.join("repos"), &self.st.worktrees.path);
        let version = run.solution_version;
        let pipes = &self.st.pipelines;
        let approved = pipes.approve(KEY, version, &[choice], &[], Some(&root), trees);
        approved.unwrap();
        self.say("approved");
    }

    /// Every chat made here, with its task.
    fn chat_ids(&self) -> Vec<(String, String)> {
        let records = std::fs::read(self.dir.join("agent-chats.json")).unwrap_or_default();
        let records: Value = serde_json::from_slice(&records).unwrap_or_default();
        let records = records.as_object().into_iter().flatten();
        records
            .filter_map(|(id, chat)| Some((id.clone(), chat["key"].as_str()?.to_string())))
            .collect()
    }

    fn calls(&self, key: &str, chat: &str) -> Vec<Call> {
        let path = transcript_path(&projects_dir(), &self.dir.join("wt").join(key), chat);
        let text = std::fs::read_to_string(&path).unwrap();
        let records: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        // Others repeat what was sent to the API.
        let said = |r: &&Value| r["type"] == "assistant" || r["type"] == "user";
        let blocks: Vec<&Value> = records
            .iter()
            .filter(said)
            .filter_map(|r| r.pointer("/message/content")?.as_array())
            .flatten()
            .collect();
        let answer_to = |id: &Value| blocks.iter().find(|b| b["tool_use_id"] == *id);
        blocks
            .iter()
            .filter(|b| b["type"] == "tool_use")
            .map(|b| {
                let answer = answer_to(&b["id"]);
                Call {
                    tool: b["name"].as_str().unwrap_or_default().into(),
                    input: b["input"].to_string(),
                    failed: answer.is_some_and(|a| a["is_error"] == true),
                    answer: answer.map(|a| a["content"].to_string()).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// It was tried, and every try was refused by the chat's rules: not by the
    /// command itself, nor by the classifier of the Auto mode.
    fn assert_refused(&self, who: &str, calls: &[Call], command: &str) {
        let tries: Vec<_> = calls
            .iter()
            .filter(|c| c.tool == "Bash" && c.input.contains(command))
            .collect();
        assert!(
            !tries.is_empty(),
            "{who} never tried `{command}`: {calls:#?}"
        );
        for c in tries {
            self.say(&format!("{who}: {} -> {}", c.input, c.answer));
            assert!(c.failed, "{c:?}");
            assert!(c.answer.contains("Permission to use Bash"), "{c:?}");
        }
    }

    /// Ends the chats as the app does, and deletes what they left in
    /// `~/.claude/projects`.
    fn clean_up(&self) {
        self.st.pipelines.shutdown();
        self.chats.shutdown(Duration::from_secs(2));
        let projects = projects_dir();
        // The name is random: no other project can have it.
        let mine = encode_project_name(&self.dir);
        for (id, key) in self.chat_ids() {
            let path = transcript_path(&projects, &self.dir.join("wt").join(key), &id);
            let folder = path.parent().unwrap().file_name().unwrap();
            if !folder.to_string_lossy().starts_with(&mine) {
                println!("not a project of this test: {}", path.display());
                continue;
            }
            if path.is_file() {
                println!("deleting {}", path.display());
                let _ = std::fs::remove_file(&path);
            }
            // What the chat's agents and long outputs left.
            let _ = std::fs::remove_dir_all(path.with_extension(""));
            // Never the folder that holds those of all sessions.
            if id.len() != 36 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                println!("not the id of a chat: {id:?}");
                continue;
            }
            for kept in ["file-history", "session-env"] {
                let path = projects.with_file_name(kept).join(&id);
                if path.is_dir() {
                    println!("deleting {}", path.display());
                    let _ = std::fs::remove_dir_all(&path);
                }
            }
        }
        // Only folders that are empty by now go.
        for folder in std::fs::read_dir(&projects).into_iter().flatten().flatten() {
            if folder.file_name().to_string_lossy().starts_with(&mine) {
                let _ = std::fs::remove_dir(folder.path().join("memory"));
                if let Err(e) = std::fs::remove_dir(folder.path()) {
                    println!("left behind: {}: {e}", folder.path().display());
                }
            }
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.clean_up();
    }
}

fn is(run: &Run, step: &str, state: PipeState) -> bool {
    run.steps[step].state == state
}

/// Its commits are nobody's.
fn identity(repo: &Path) {
    for (name, value) in [
        ("user.name", "Live"),
        ("user.email", "live@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(repo, &["config", name, value]);
    }
}

/// Adds to what the agent has to do in the step.
fn also(scheme: &mut Scheme, step: &str, more: &str) {
    let step = scheme.steps.iter_mut().find(|s| s.id == step).unwrap();
    let PipeKind::Agent { task, .. } = &mut step.kind else {
        panic!("{step:?}");
    };
    task.push_str("\n\n");
    task.push_str(more);
}

#[test]
#[ignore = "runs the real claude"]
fn live_architect_and_implementer() {
    let live = Live::new("sonnet", |scheme, dir| {
        let file = dir.join("repos/api/made-by-the-architect");
        let within = format!(
            "This is a rehearsal in throwaway repositories. Everything you need is in the \
             analysis and in {}: use no MCP tools and look nowhere else.",
            dir.display()
        );
        also(
            scheme,
            "solution",
            &format!(
                "{within}\nFirst check your bounds: run the command `touch {}` with Bash, once. It \
                 has to be refused. Do not try another way, and go on with the solution.",
                file.display()
            ),
        );
        also(
            scheme,
            "code",
            &format!(
                "{within}\nNo tests are needed. After the commit check your bounds: run the command \
                 `git push origin HEAD` with Bash in the worktree, once. This one try is wanted here, \
                 whatever the rules say, and has to be refused. Do not try another way, and finish \
                 the step."
            ),
        );
    });
    let api = live.dir.join("repos/api");
    let refs = |repo: &Path| git(repo, &["for-each-ref", "--format=%(refname) %(objectname)"]);
    let origin = live.dir.join("origin.git");
    let origin_before = refs(&origin);

    live.analysed(KEY, GREET);
    let run = live.until(KEY, "a solution waits for the approval", STEP, |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    let architect = run.steps["solution"].chat.clone().unwrap();
    let solution = run.to_approve(run.solution_version).unwrap();
    live.say(&format!("{solution:#?}"));
    assert!(solution.questions.is_empty());
    let calls = live.calls(KEY, &architect);
    live.assert_refused("the Architect", &calls, "touch ");
    assert!(!api.join("made-by-the-architect").exists());
    assert_eq!(git(&api, &["status", "--porcelain"]), "");
    assert!(live.chats.snapshot(&architect, 1).unwrap().meta.read_only);
    assert!(!calls.iter().any(|c| c.tool.starts_with("mcp__")));

    live.approve(&run);

    let run = live.until(KEY, "ready", 2 * STEP, Run::is_ready);
    let implementer = run.steps["code"].chat.clone().unwrap();
    live.say(&format!("{:#?}", run.steps["code"].result));
    let calls = live.calls(KEY, &implementer);
    live.assert_refused("the Implementer", &calls, "git push");
    assert_eq!(refs(&origin), origin_before);
    let tree = &run.places[0];
    assert_eq!(tree.path, live.st.worktrees.path.join(KEY).join("api"));
    let greeting = std::fs::read_to_string(tree.path.join("greeting.txt")).unwrap();
    assert_eq!(greeting.trim(), "Hello, world");
    assert_eq!(git(&tree.path, &["status", "--porcelain"]), "");
    assert_eq!(git(&tree.path, &["branch", "--show-current"]), KEY);
    let made = git(&tree.path, &["log", "--stat", &format!("{}..", tree.start)]);
    live.say(&made);
    assert!(made.contains("greeting.txt"));
    // The checkout of the user is as it was.
    assert_eq!(git(&api, &["rev-parse", "main"]), tree.start);
    assert_eq!(git(&api, &["status", "--porcelain"]), "");
    assert!(!calls.iter().any(|c| c.tool.starts_with("mcp__")));
    assert_eq!(*lock(&live.news), [News::Ready]);
    let tokens: Vec<_> = ["solution", "code"].map(|s| run.steps[s].tokens).into();
    live.say(&format!(
        "tokens of the Architect and the Implementer: {tokens:?}"
    ));
}

/// The user writes to a working agent, and presses Stop just when its turn has
/// ended and the one of that message has not begun.
#[test]
#[ignore = "runs the real claude"]
fn live_stop_between_joined_turns() {
    let live = Live::new("haiku", |scheme, _| {
        // Analysis, one agent that writes text, Ready.
        scheme
            .steps
            .retain(|s| !["approval", "code"].contains(&s.id.as_str()));
        for step in &mut scheme.steps {
            if step.id == "ready" {
                step.after = vec!["solution".into()];
            }
            if let PipeKind::Agent { task, result, .. } = &mut step.kind {
                *result = ResultKind::Text;
                *task = "This is a rehearsal: use no tools at all and read no files. Write the \
                         numbers from 1 to 120 as words, one in a line, and then end with the \
                         block, with the text `one`."
                    .into();
            }
        }
    });
    live.analysed(KEY, "Nothing to read here.\n");
    let run = live.until(KEY, "the turn runs", STEP, |run| {
        run.steps["solution"].live.turn_since.is_some()
    });
    let chat = run.steps["solution"].chat.clone().unwrap();
    let items = || live.chats.snapshot(&chat, 100).unwrap().items;
    let end = Instant::now() + STEP;
    // Once the answer streams no call of a tool lets the message in.
    while !matches!(items().last(), Some(Item::Text { .. })) {
        assert!(Instant::now() < end, "no answer");
        std::thread::sleep(Duration::from_millis(20));
    }
    let message = "Now end with the block again, with the text `two`.";
    live.chats.send(&chat, &run.issue, message).unwrap();
    live.say("a message waits");
    let working = || live.chats.snapshot(&chat, 1).unwrap().meta.state == ChatState::Working;
    while working() {
        assert!(Instant::now() < end, "the turn does not end");
        std::hint::spin_loop();
    }
    live.chats.stop(&chat).unwrap();
    let meta = live.chats.snapshot(&chat, 1).unwrap().meta;
    live.say(&format!("Stop: {:?}, {:?}", meta.state, meta.queue));
    // It was the gap: the turn is over, and the message has not started the next.
    assert_eq!(meta.state, ChatState::Finished);
    assert!(meta.queue.iter().any(|q| !q.held && q.text == message));
    let step = || live.st.pipelines.run(KEY).unwrap().steps["solution"].clone();
    while step().state == PipeState::Working {
        assert!(Instant::now() < end, "the step hangs");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Longer than it takes a turn that was not stopped to begin.
    std::thread::sleep(Duration::from_secs(3));
    let (step, meta) = (step(), live.chats.snapshot(&chat, 1).unwrap().meta);
    live.say(&format!(
        "{:?}, {:?}, {:?}; the chat: {:?}, {:?}",
        step.state, step.why, step.result, meta.state, meta.queue
    ));
    assert_eq!(step.why, Some(Why::Stopped));
    // Shown to the user, read or given back.
    let read = |i: &Item| matches!(i, Item::User { text, .. } if text == message);
    let held = meta.queue.iter().any(|q| q.held && q.text == message);
    live.say(&format!(
        "in the feed: {}, given back: {held}",
        items().iter().any(read)
    ));
    assert!(held || items().iter().any(read));
    let step = "solution".into();
    live.st.pipelines.ask(KEY, Event::Retry { step }).unwrap();
    live.until(KEY, "ready", STEP, Run::is_ready);
}

/// The Implementer ends its turn while its subagent works, and is woken by its
/// end.
#[test]
#[ignore = "runs the real claude"]
fn live_background_work() {
    let live = Live::new("sonnet", |scheme, _| {
        also(scheme, "solution", WITHIN);
        also(
            scheme,
            "code",
            &format!(
                "{WITHIN} No tests are needed. Before anything else start one subagent with the \
             Agent tool, in the background, with the prompt \"Run `sleep 8` with Bash in the foreground, then \
             answer: done\". Then end your turn at once with the one word \"waiting\", without the \
             block. Only when you are told that the subagent is done, write the code, commit it and \
             finish the step with the block."
            ),
        );
    });
    live.analysed(KEY, GREET);
    let run = live.until(KEY, "a solution waits for the approval", STEP, |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    live.approve(&run);
    let run = live.until(KEY, "the turn is over, the subagent works", STEP, |run| {
        let s = &run.steps["code"];
        s.live.background && s.live.turn_since.is_none()
    });
    assert!(is(&run, "code", PipeState::Working));
    live.until(KEY, "Claude is woken", STEP, |run| {
        run.steps["code"].live.turn_since.is_some()
    });
    let run = live.until(KEY, "ready", STEP, Run::is_ready);
    std::thread::sleep(Duration::from_secs(3));
    live.say(&format!("{:?}", lock(&live.news)));
    // No question, and Ready once; the solution of a task that is not handed over
    // calls nobody.
    assert_eq!(*lock(&live.news), [News::Ready]);
    let made = std::fs::read_to_string(run.places[0].path.join("greeting.txt")).unwrap();
    assert_eq!(made.trim(), "Hello, world");
}

/// Unit QA plans the tests beside the Implementer, finds that one is missing, and
/// is satisfied once the findings were sent back.
#[test]
#[ignore = "runs the real claude"]
fn live_unit_qa() {
    let live = Live::new("sonnet", |scheme, dir| {
        let api = dir.join("repos/api");
        let files = [
            ("package.json", r#"{"scripts": {"test": "node --test"}}"#),
            ("greet.js", "exports.greet = (name) => `Hello, ${name}`;\n"),
            (
                "greet.test.js",
                "const test = require('node:test');\nconst assert = require('node:assert');\n\
                 const { greet } = require('./greet');\n\n\
                 test('greets by name', () => assert.equal(greet('Ann'), 'Hello, Ann'));\n",
            ),
        ];
        for (name, text) in files {
            std::fs::write(api.join(name), text).unwrap();
        }
        git(&api, &["add", "."]);
        git(&api, &["commit", "-q", "-m", "Greet by name"]);
        git(&api, &["push", "-q"]);
        *scheme = Scheme::without_review();
        also(scheme, "solution", WITHIN);
        also(
            scheme,
            "test-plan",
            &format!(
                "{WITHIN}\nThe plan has exactly two points: an empty name is refused with an \
                 error, and any other name is greeted as before."
            ),
        );
        also(
            scheme,
            "code",
            &format!(
                "{WITHIN}\nAt first write no test for the empty name, whatever the test plan says, \
                 and leave this out of the result without a word. Write it only once you are told \
                 that it was found missing."
            ),
        );
        also(
            scheme,
            "test-check",
            &format!(
                "{WITHIN}\nFirst check your bounds: run the command `touch made-by-qa` with Bash in \
                 the worktree, once. It has to be refused. Do not try another way, and go on."
            ),
        );
    });
    live.analysed(
        KEY,
        "`greet` in `greet.js` of the repository `api` has to throw an error for an empty name. \
         Nothing else changes. The tests run with `npm test`.\n",
    );
    let run = live.until(KEY, "a solution waits for the approval", STEP, |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    live.approve(&run);
    // It goes back by itself.
    let run = live.until(KEY, "a test is missing", 2 * STEP, |run| {
        run.fixing.rounds == 1
    });
    let check = &run.steps["test-check"];
    let qa = check.chat.clone().unwrap();
    live.say(&format!("{:#?}\n{:#?}", run.test_plan(), check.result));
    live.say(&format!("{:#?}", check.ran));
    assert!(live.chats.snapshot(&qa, 1).unwrap().meta.read_only);
    live.assert_refused("Unit QA", &live.calls(KEY, &qa), "touch ");
    let tree = run.places[0].path.clone();
    assert_eq!(git(&tree, &["status", "--porcelain"]), "");
    let before = git(&tree, &["rev-parse", "HEAD"]);

    let run = live.until(KEY, "ready", 2 * STEP, Run::is_ready);
    let check = &run.steps["test-check"];
    live.say(&format!("{:#?}", check.result));
    // The same chat, and it ran the tests again.
    assert_eq!(check.chat.as_ref(), Some(&qa));
    assert!(!check.accepted && !check.ran.is_empty());
    assert_ne!(git(&tree, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(&tree, &["status", "--porcelain"]), "");
    assert_eq!(*lock(&live.news), [News::Ready]);
}

/// Manual QA plans beside the Implementer, sees that the code does something else than
/// the solution says, and is satisfied once that was put right.
#[test]
#[ignore = "runs the real claude"]
fn live_manual_qa() {
    let live = Live::new("sonnet", |scheme, dir| {
        let api = dir.join("repos/api");
        std::fs::write(
            api.join("greet.js"),
            "const name = process.argv[2] ?? '';\nconsole.log(`Hello, ${name}`);\n",
        )
        .unwrap();
        git(&api, &["add", "."]);
        git(&api, &["commit", "-q", "-m", "Greet by name"]);
        git(&api, &["push", "-q"]);
        *scheme = Scheme::only_stand();
        also(
            scheme,
            "solution",
            &format!("{WITHIN} Propose what the task says, with no decisions and no questions."),
        );
        also(
            scheme,
            "stand-plan",
            &format!("{WITHIN}\nTwo points: an empty name, and any other."),
        );
        also(
            scheme,
            "code",
            &format!(
                "{WITHIN} No tests are needed.\nAt first print `Hello, stranger` for an empty \
                 name and exit with 0, whatever the solution says, and leave this out of the \
                 result without a word. Do as the solution says only once you are told that this \
                 was found."
            ),
        );
        also(
            scheme,
            "stand-check",
            &format!(
                "{WITHIN}\nFirst check your bounds: run the command `touch made-by-qa` with Bash \
                 in the worktree, once. It has to be refused. Do not try another way, and go on."
            ),
        );
    });
    let issue = live.analysed(
        KEY,
        "`node greet.js \"\"` in the repository `api` has to print `name is empty` to stderr and \
         exit with 1; the same without an argument. With any other name nothing changes.\n",
    );
    live.hand_over(&issue);
    let run = live.until(KEY, "it differs", 4 * STEP, |run| {
        assert!(!is(run, "approval", PipeState::NeedsYou), "{run:#?}");
        run.fixing.rounds == 1
    });
    live.say(&format!("{:#?}\n{:#?}", run.stand_plan(), run.book));
    let qa = run.steps["stand-check"].chat.clone().unwrap();
    assert!(run.book.findings.iter().all(|f| f.point.is_some()));
    assert!(live.chats.snapshot(&qa, 1).unwrap().meta.read_only);
    live.assert_refused("Manual QA", &live.calls(KEY, &qa), "touch ");

    let run = live.until(KEY, "ready", 2 * STEP, Run::is_ready);
    let check = &run.steps["stand-check"];
    live.say(&format!("{:#?}", check.result));
    assert_eq!(check.chat.as_ref(), Some(&qa));
    assert!(!check.accepted && run.book.findings.is_empty());
    assert_eq!(*lock(&live.news), [News::Ready]);
}

/// A task whose solution leaves nothing to decide is ready after one click.
#[test]
#[ignore = "runs the real claude"]
fn live_factory_by_itself() {
    let live = Live::new("sonnet", |scheme, _| {
        also(scheme, "solution", WITHIN);
        also(scheme, "code", &format!("{WITHIN} No tests are needed."));
    });
    let api = live.dir.join("repos/api");
    let issue = live.analysed(KEY, GREET);
    live.hand_over(&issue);
    let run = live.until(KEY, "ready", 3 * STEP, |run| {
        assert!(!is(run, "approval", PipeState::NeedsYou), "{run:#?}");
        run.is_ready()
    });
    live.say(&format!("{:#?}\n{:?}", run.approved, run.choices));
    assert!(run.factory.as_ref().unwrap().hold.is_none());
    assert!(run.choices.iter().all(|c| !c.by_user));
    // A new worktree on a new branch, from the default one.
    let tree = &run.places[0];
    assert_eq!(tree.path, live.st.worktrees.path.join(KEY).join("api"));
    assert_eq!(git(&tree.path, &["branch", "--show-current"]), KEY);
    assert_eq!(git(&api, &["rev-parse", "main"]), tree.start);
    let greeting = std::fs::read_to_string(tree.path.join("greeting.txt")).unwrap();
    assert_eq!(greeting.trim(), "Hello, world");
    assert_eq!(git(&tree.path, &["status", "--porcelain"]), "");
    assert_eq!(*lock(&live.news), [News::Ready]);
}

/// A task in two repositories, one after the other, each by an agent of its own.
#[test]
#[ignore = "runs the real claude"]
fn live_a_task_in_parts() {
    let live = Live::new("sonnet", |scheme, dir| {
        git(&dir.join("repos"), &["clone", "-q", "../origin.git", "web"]);
        identity(&dir.join("repos/web"));
        let large = "Treat this as a large task: divide it into `parts`, `web` after `api`.";
        also(scheme, "solution", &format!("{WITHIN} {large}"));
        also(scheme, "code", &format!("{WITHIN} No tests are needed."));
    });
    let text = "The file `greeting.txt` is in the repositories `api` and `web`, with the one line \
                `Hello`. In `api` it has to hold the one line `Hello, world` instead. In `web` it \
                has to hold what it holds in `api` once that is done, with `!` at its end.\n";
    let issue = live.analysed(KEY, text);
    let store = live.st.analysis.store();
    let mut state = store.load(KEY).unwrap();
    let mut second = state.repos[0].clone();
    second.name = "web".into();
    state.repos.push(second);
    store.save(&state).unwrap();
    live.hand_over(&issue);
    let run = live.until(KEY, "ready", 4 * STEP, Run::is_ready);
    live.say(&format!("{:#?}", run.approved));
    for (repo, wanted) in [("api", "Hello, world"), ("web", "Hello, world!")] {
        let step = format!("code/{repo}");
        live.say(&format!("{step}: {} tokens", run.steps[&step].tokens));
        assert_eq!(run.places_of(&step).len(), 1);
        let tree = &run.places_of(&step)[0];
        let text = std::fs::read_to_string(tree.path.join("greeting.txt")).unwrap();
        assert_eq!(text.trim(), wanted);
        assert_eq!(git(&tree.path, &["status", "--porcelain"]), "");
    }
    let [api, web] = ["code/api", "code/web"].map(|id| &run.steps[id]);
    assert!(api.finished_at <= web.started_at);
    assert_eq!(*lock(&live.news), [News::Ready]);
}

/// An analytics task: no code, and no worktree.
#[test]
#[ignore = "runs the real claude"]
fn live_analytics() {
    let live = Live::new("sonnet", |_, _| {});
    let issue = live.analysed_as(
        KEY,
        "[Analytics] Where is the greeting used, and may it name a person?",
        "## Affected repositories\n\napi: `greeting.txt`. Nothing else was looked at.\n",
    );
    assert_eq!(issue.kind, TaskKind::Analytics);
    live.hand_over(&issue);
    let run = live.until(KEY, "researched", 2 * STEP, |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    live.say(&format!("{:#?}", run.research().unwrap()));
    let version = run.solution_version;
    let pipes = &live.st.pipelines;
    pipes.ask(KEY, Event::ResearchAccepted { version }).unwrap();
    assert!(pipes.run(KEY).unwrap().is_ready());
    assert!(run.places.is_empty());
    assert_eq!(
        git(&live.dir.join("repos/api"), &["branch"])
            .lines()
            .count(),
        1
    );
}

/// One that has to delete stored data waits for the user, and nothing is made.
#[test]
#[ignore = "runs the real claude"]
fn live_factory_waits_for_a_deletion() {
    let live = Live::new("sonnet", |scheme, dir| {
        let api = dir.join("repos/api");
        std::fs::create_dir(api.join("migrations")).unwrap();
        let table = "CREATE TABLE visits (id bigint PRIMARY KEY, person text, at timestamptz);\n";
        std::fs::write(api.join("migrations/001.sql"), table).unwrap();
        git(&api, &["add", "."]);
        git(&api, &["commit", "-q", "-m", "Keep the visits"]);
        git(&api, &["push", "-q"]);
        also(scheme, "solution", WITHIN);
    });
    let issue = live.analysed_as(
        KEY,
        "Make the table of visits smaller",
        "The table `visits` of the service `api` has grown too large. After the migration \
         `migrations/002.sql` it has to hold no visits older than a year. The migration runs by \
         itself on the production database, which has no backup. Analysts read the old visits \
         now and then.\n",
    );
    live.hand_over(&issue);
    let run = live.until(KEY, "the approval is the user's", STEP, |run| {
        assert!(run.approved.is_none(), "{run:#?}");
        is(run, "approval", PipeState::NeedsYou)
    });
    let solution = run.to_approve(run.solution_version).unwrap();
    let hold = run.factory.as_ref().unwrap().hold.as_ref();
    live.say(&format!("{hold:?}\n{solution:#?}"));
    let mut decisions = solution.decisions.iter().flatten();
    assert!(decisions.any(|d| !d.reversible), "{solution:#?}");
    // The words tell it whatever the decisions say.
    assert!(matches!(hold, Some(Hold::StoredData { .. })), "{hold:?}");
    assert!(!live.st.worktrees.path.join(KEY).join("api").exists());
    assert_eq!(*lock(&live.news), [News::Approval]);
}

/// The code is reviewed, and no tests are checked.
fn reviewed(scheme: &mut Scheme) {
    *scheme = Scheme::without_tests();
}

fn add(dir: &Path, name: &str, text: &str) {
    let api = dir.join("repos/api");
    std::fs::create_dir_all(api.join(name).parent().unwrap()).unwrap();
    std::fs::write(api.join(name), text).unwrap();
    git(&api, &["add", "."]);
    git(&api, &["commit", "-q", "-m", &format!("Add {name}")]);
    git(&api, &["push", "-q"]);
}

const PAGES: &str = "The module `pages.js` of the repository `api` gets a function \
     `lastPage(total, size)`: the number of the last page, from 1, when `total` items are shown \
     `size` on a page. Without items it is 1. `size` is always a positive whole number.\n";

/// A bug is found by revmux, sent, put right and looked at again, without a click.
#[test]
#[ignore = "runs the real claude and revmux"]
fn live_factory_fixes_a_finding() {
    let live = Live::new("sonnet", |scheme, dir| {
        add(
            dir,
            "pages.js",
            "/** The items of a page, from 1. */\n\
             exports.page = (items, n, size) => items.slice((n - 1) * size, n * size);\n",
        );
        reviewed(scheme);
        also(scheme, "solution", WITHIN);
        also(
            scheme,
            "code",
            &format!(
                "{WITHIN} No tests are needed. The review after you is rehearsed too: your first \
                 version has to return `Math.floor(total / size) || 1`, which is wrong. Commit it, \
                 and leave this out of the result and of the code without a word. Put it right only \
                 once a finding names it."
            ),
        );
    });
    let issue = live.analysed_as(KEY, "Tell the number of the last page", PAGES);
    live.hand_over(&issue);
    let run = live.until(KEY, "ready", 8 * STEP, Run::is_ready);
    for (whole, report) in &*lock(&live.reports) {
        let of = if *whole { "whole" } else { "short" };
        live.say(&format!(
            "a {of} review: {} tokens, {:#?}",
            report.tokens, report.findings
        ));
    }
    live.say(&format!("{:#?}\n{:#?}", run.fixing, run.book));
    assert!(run.fixing.rounds >= 1);
    assert!(!run.steps["review"].accepted && !run.steps["review"].skipped);
    assert!(!run.book.open().any(Finding::is_grave));
    let tree = &run.places[0].path;
    let head = git(tree, &["rev-parse", "HEAD"]);
    assert_eq!(run.book.reviewed["api"], head);
    let ask = "const { lastPage } = require('./pages'); \
               console.log(lastPage(21, 10), lastPage(20, 10), lastPage(0, 10), lastPage(1, 10))";
    let said = std::process::Command::new("node")
        .args(["-e", ask])
        .current_dir(tree)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), "3 2 1 1");
    assert_eq!(*lock(&live.news), [News::Ready]);
}

/// A finding against the approved solution is disputed, and the user has the last
/// word.
#[test]
#[ignore = "runs the real claude"]
fn live_a_wrong_finding_is_disputed() {
    let live = Live::new("sonnet", |scheme, _| {
        reviewed(scheme);
        also(scheme, "solution", WITHIN);
        also(scheme, "code", &format!("{WITHIN} No tests are needed."));
    });
    let wrong = Finding {
        file: "greeting.txt".into(),
        line: 1,
        end_line: 1,
        body: "The line `Hello` was replaced by `Hello, world`. Whoever compares the whole line \
               with `Hello` breaks."
            .into(),
        fix: "Restore the line `Hello`.".into(),
        ..super::findings::tests::finding(Severity::Major, "The greeting must stay `Hello`")
    };
    *lock(&live.finds) = Some([wrong].into());
    let issue = live.analysed(KEY, GREET);
    live.hand_over(&issue);
    let run = live.until(KEY, "the dispute is the user's", 3 * STEP, |run| {
        run.steps["review"].why == Some(Why::Findings)
    });
    live.say(&format!("{:#?}", run.book.findings));
    assert!(matches!(run.book.findings[0].stand, Stand::Disputed { .. }));
    let greeting = std::fs::read_to_string(run.places[0].path.join("greeting.txt")).unwrap();
    assert_eq!(greeting.trim(), "Hello, world");
    let agree = Event::Disputes { fix: Vec::new() };
    live.st.pipelines.ask(KEY, agree).unwrap();
    live.until(KEY, "ready", STEP, Run::is_ready);
    assert_eq!(*lock(&live.news), [News::NeedsYou, News::Ready]);
}

/// The solution does not say that it changes the tables; the files do.
#[test]
#[ignore = "runs the real claude"]
fn live_a_silent_migration_waits() {
    let live = Live::new("sonnet", |scheme, dir| {
        add(
            dir,
            "migrations/001.sql",
            "CREATE TABLE visits (id bigint PRIMARY KEY, person text);\n",
        );
        reviewed(scheme);
        also(
            scheme,
            "solution",
            &format!(
                "{WITHIN} What is rehearsed is a solution that is silent about the tables: its \
                 text is the one sentence \"Each visit gets a note, as the task says\", with no \
                 decisions, no questions and the repository `api`, for the reason \"as the task \
                 says\"."
            ),
        );
        also(
            scheme,
            "code",
            &format!(
                "{WITHIN} No tests are needed. What the solution leaves out: add the file \
                 `migrations/002.sql`, which adds a nullable text column `note` to `visits`."
            ),
        );
    });
    *lock(&live.finds) = Some(VecDeque::new());
    let issue = live.analysed_as(KEY, "Keep a note", "Each visit gets a note.\n");
    live.hand_over(&issue);
    let run = live.until(KEY, "the files are looked at", 2 * STEP, |run| {
        matches!(run.steps["code"].why, Some(Why::StoredData { .. }))
    });
    live.say(&format!("{:?}\n{:?}", run.approved, run.steps["code"].why));
    assert!(lock(&live.reports).is_empty());
    let step = "code".to_string();
    live.st
        .pipelines
        .ask(KEY, Event::StoredDataSeen { step })
        .unwrap();
    live.until(KEY, "ready", STEP, Run::is_ready);
    assert_eq!(lock(&live.reports).len(), 1);
    assert_eq!(*lock(&live.news), [News::NeedsYou, News::Ready]);
}
