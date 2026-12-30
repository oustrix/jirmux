use super::*;
use crate::analysis::runner::Runner;
use crate::analysis::store::{AnalysisState, RepoMeta, Status};
use crate::chat::manager::{self, TurnEnd};
use crate::pipeline::engine::Owed;
use crate::pipeline::factory::{Choice, HandOver};
use crate::pipeline::places::PlaceState;
use crate::pipeline::result::{Decision, Solution};

use crate::pipeline::store::RunStore;
use crate::testing::git;

const SOLUTION: &str = "```jirmux-result\n{\"text\": \"**One**\", \"repos\": [{\"name\": \"api\"}], \"decisions\": []}\n```";
const CODE: &str = "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";

/// Its chats are called as their steps, and take every message in silence.
pub(crate) struct Quiet;

impl Quiet {
    /// The id of every message.
    pub const MESSAGE: &str = "m";
}

impl World for Quiet {
    fn config(&self) -> PipelineConfig {
        PipelineConfig::default()
    }
    fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
        let (scheme, agents) = plan(&nowhere(), Path::new("/nowhere/pipeline.toml"), kind)?;
        let research = kind.ends_in_research();
        Ok((if research { scheme } else { Scheme::plain() }, agents))
    }
    fn analysis(&self, _key: &str) -> Option<(i64, PathBuf)> {
        Some((1, "/a.md".into()))
    }
    fn start_chat(&self, _: &Issue, step: &PipeStep, _: &Agent) -> Result<String, String> {
        Ok(step.id.clone())
    }
    fn send(&self, _: &str, _: &Issue, _: &str) -> Result<Taken, ChatError> {
        Ok(Taken {
            message: Quiet::MESSAGE.into(),
            turn: 1,
        })
    }
    fn stop_chat(&self, _: &str) -> u64 {
        0
    }
    fn unheard(&self, _: &str, _: bool) {}
    fn quiet_for(&self, _: &str) -> Option<manager::Quiet> {
        None
    }
    fn make_places(&self, _: &str, _: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
        Ok(Vec::new())
    }
    fn review(&self, _: &str, _: &Job, _: &Cancel, _: &dyn Fn(&str)) -> Result<Report, Failure> {
        unreachable!()
    }
    fn command(&self, _: &str, _: &Task, _: &Cancel) -> Result<CommandRun, Broken> {
        unreachable!()
    }
    fn changed(&self, _: &str) {}
    fn notify(&self, _: &Issue, _: News, _: &str) {}
    fn now(&self) -> i64 {
        10
    }
}

/// Waits until the run is as wanted.
pub(crate) fn until(st: &AppState, what: &str, wanted: impl Fn(&Run) -> bool) {
    for _ in 0..500 {
        if st.pipelines.run("K-1").is_some_and(|run| wanted(&run)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what}: {:?}", st.pipelines.run("K-1"));
}

pub(crate) fn is(run: &Run, step: &str, state: PipeState) -> bool {
    run.steps[step].state == state
}

pub(crate) fn issue(key: &str) -> Issue {
    Issue {
        key: key.into(),
        summary: "Add a field".into(),
        ..Issue::default()
    }
}

fn nowhere() -> AgentStore {
    AgentStore::new("/nowhere".into())
}

fn run_of(key: &str) -> Run {
    let (scheme, agents) = Quiet.plan(TaskKind::Other).unwrap();
    Run::new(issue(key), scheme, agents, 5, 10)
}

/// The default scheme with one step as told, those before it done.
pub(crate) fn run_at(step: &str, state: PipeState, why: Option<Why>) -> Run {
    let mut run = run_of("K-1");
    for id in run.scheme.ancestors(step) {
        run.steps.get_mut(&id).unwrap().state = PipeState::Done;
    }
    let s = run.steps.get_mut(step).unwrap();
    (s.state, s.why) = (state, why);
    for id in ["solution", "code"] {
        run.steps.get_mut(id).unwrap().chat = Some(id.into());
    }
    run
}

pub(crate) fn solution(text: &str, repos: &[&str]) -> Solution {
    let repo = |name: &&str| WantedRepo {
        name: name.to_string(),
        why: String::new(),
    };
    Solution {
        text: text.into(),
        repos: repos.iter().map(repo).collect(),
        questions: Vec::new(),
        decisions: Some(Vec::new()),
        parts: Vec::new(),
    }
}

/// A research of one point, which waits for the user.
pub(crate) fn researched() -> Run {
    let (scheme, agents) = Quiet.plan(TaskKind::Analytics).unwrap();
    let issue = Issue {
        kind: TaskKind::Analytics,
        ..issue("K-1")
    };
    let mut run = Run::new(issue, scheme, agents, 5, 10);
    let research = serde_json::json!({
        "kind": "research", "text": "**Now** `a|b`", "summary": "## All\n\n**x**",
        "points": [{"id": 1, "question": "Which?"}]
    });
    for id in ["analysis", "research"] {
        run.steps.get_mut(id).unwrap().state = PipeState::Done;
    }
    let s = run.steps.get_mut("research").unwrap();
    s.chat = Some("research".into());
    s.result = Some(serde_json::from_value(research).unwrap());
    let s = run.steps.get_mut("approval").unwrap();
    (s.state, s.why) = (PipeState::NeedsYou, Some(Why::Approval));
    run
}

#[test]
fn a_research_is_shown_and_told() {
    let run = researched();
    let shown = view(Some(run.clone()), None, None, |_| panic!("no worktrees"));
    let research = shown.research.unwrap();
    assert!(research.text_html.contains("<strong>Now</strong>"));
    assert_eq!(research.summary_wiki, "h2. All\n\n*x*");
    assert!(!shown.other_kind);
    assert_eq!(shown.hand_over, Some(HandOverBy::Approval));
    let told = summary(&run).unwrap().1;
    assert!(told.research && !told.calls);
    assert_eq!(told.asks.as_deref(), Some("research to discuss"));
    assert_eq!(told.chat.as_deref(), Some("research"));
    assert_eq!(news_label(&run, "approval"), "research to discuss");
}

#[test]
fn a_run_of_another_kind_can_only_be_made_anew() {
    let mut run = run_at("approval", PipeState::NeedsYou, Some(Why::Approval));
    let code = StepResult::Solution(solution("One", &["api"]));
    run.steps.get_mut("solution").unwrap().result = Some(code);
    run.issue.kind = TaskKind::Analytics;
    let shown = view(Some(run), None, None, |_| panic!("no worktrees"));
    assert!(shown.other_kind);
    let told = summary(shown.run.as_ref().unwrap()).unwrap().1;
    assert!(told.other_kind && told.can_hand_over && told.decisions.is_none());
    assert_eq!(
        told.asks.as_deref(),
        Some("the kind of the task has changed")
    );
    assert_eq!(shown.hand_over, Some(HandOverBy::Rule));
}

#[test]
fn labels_of_every_state() {
    use ChatState as C;
    use PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};
    let failed = Why::Failed {
        message: "x".into(),
    };
    let repos = Why::Repos { repos: Vec::new() };
    let limit = Why::Limit { until: 5, of: None };
    #[rustfmt::skip]
    let table = [
        ("approval", NeedsYou, Some(Why::Approval), C::NeedsYou, "approve the solution", Some("solution")),
        ("solution", NeedsYou, Some(Why::Question), C::NeedsYou, "question", Some("solution")),
        ("code", NeedsYou, Some(Why::NoBlock), C::NeedsYou, "failed", Some("code")),
        ("code", NeedsYou, Some(Why::Tests), C::NeedsYou, "tests to look at", Some("code")),
        ("code", NeedsYou, Some(failed), C::NeedsYou, "failed", Some("code")),
        ("code", NeedsYou, Some(Why::ChatDeleted), C::NeedsYou, "failed", Some("code")),
        ("code", NeedsYou, Some(Why::Stopped), C::NeedsYou, "interrupted", Some("code")),
        ("code", NeedsYou, Some(repos), C::NeedsYou, "another repository", Some("code")),
        ("code", Interrupted, Some(Why::Restarted), C::NeedsYou, "interrupted", Some("code")),
        ("code", Interrupted, Some(Why::Stopped), C::NotRunning, "interrupted", Some("code")),
        ("code", Interrupted, Some(limit), C::NotRunning, "interrupted", Some("code")),
        ("solution", Working, None, C::Working, "preparing: solution", Some("solution")),
        ("code", Waiting, None, C::NotRunning, "preparing: code", Some("code")),
        ("ready", Done, None, C::Finished, "ready", None),
    ];
    for (step, state, why, shown, label, chat) in table {
        let run = run_at(step, state, why.clone());
        let s = summary(&run).unwrap().1;
        assert_eq!(
            (s.state, s.label.as_str()),
            (shown, label),
            "{step} {why:?}"
        );
        assert_eq!(s.step.to_lowercase(), step);
        assert_eq!(s.chat.as_deref(), chat, "{step}");
        if state == NeedsYou {
            assert_eq!(news_label(&run, step), label);
        }
    }

    let mut run = run_at("code", Working, None);
    run.steps.get_mut("code").unwrap().live.silent = true;
    let s = summary(&run).unwrap().1;
    assert_eq!((s.label.as_str(), s.since), ("silent", None));
    let mut handed = run_at("code", Working, None);
    handed.approved = Some(solution("One", &[]));
    assert_eq!(summary(&handed).unwrap().1.label, "factory: code");
    // More urgent than the work that goes on.
    run.offered = Some(solution("Two", &[]));
    let s = summary(&run).unwrap().1;
    assert_eq!((s.state, s.label.as_str()), (C::NeedsYou, "new solution"));
    assert_eq!(s.chat.as_deref(), Some("solution"));
    assert_eq!(news_label(&run, "solution"), "new solution");
}

#[test]
fn a_paused_pipeline_says_so() {
    use ChatState as C;
    use PipeState::{Interrupted, NeedsYou, Waiting, Working};
    let shown = |step, state, why, done: bool| {
        let mut run = run_at(step, state, why);
        run.paused = true;
        if done {
            run.issue.status_category = "done".into();
        }
        let s = summary(&run).unwrap().1;
        (s.state, s.label)
    };
    let paused = (C::NotRunning, "paused".to_string());
    for why in [
        Why::Restarted,
        Why::Stopped,
        Why::Limit { until: 5, of: None },
    ] {
        assert_eq!(shown("code", Interrupted, Some(why), false), paused);
    }
    assert_eq!(shown("code", Waiting, None, false), paused);
    let works = shown("code", Working, None, false);
    assert_eq!(works, (C::Working, "preparing: code".into()));
    let approval = || Some(Why::Approval);
    assert_eq!(
        shown("approval", NeedsYou, approval(), false).0,
        C::NeedsYou
    );
    // Nothing is left to do in a task that is done.
    assert_eq!(shown("approval", NeedsYou, approval(), true), paused);
    assert_eq!(shown("code", NeedsYou, Some(Why::Question), true), paused);
    let mut run = run_at("code", Waiting, None);
    run.offered = Some(solution("Two", &[]));
    run.issue.status_category = "done".into();
    assert_eq!(summary(&run).unwrap().1.state, C::NeedsYou);
    run.paused = true;
    assert_eq!(summary(&run).unwrap().1.state, C::NotRunning);
}

/// How it stands, the step to show, and the buttons there are.
fn at(run: &Run) -> (Standing, String, Vec<&'static str>) {
    let now = now(run);
    let can = [
        (now.can_pause, "pause"),
        (now.can_continue, "continue"),
        (now.can_stop, "stop"),
    ];
    let can = can.into_iter().filter(|(can, _)| *can).map(|(_, b)| b);
    (now.standing, now.step, can.collect())
}

#[test]
fn the_tab_offers_only_what_the_engine_takes() {
    use PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};
    let limit = Why::Limit { until: 5, of: None };
    #[rustfmt::skip]
    let table = [
        ("approval", NeedsYou, Some(Why::Approval), Standing::NeedsYou, vec!["pause"]),
        ("code", Working, None, Standing::Working, vec!["pause", "stop"]),
        ("code", Interrupted, Some(Why::Restarted), Standing::NeedsYou, vec!["pause", "continue"]),
        ("code", Interrupted, Some(Why::Stopped), Standing::Interrupted, vec!["pause", "continue"]),
        // Goes on by itself.
        ("code", Interrupted, Some(limit), Standing::Interrupted, vec!["pause"]),
        ("code", Waiting, None, Standing::Waiting, vec!["pause"]),
        ("ready", Done, None, Standing::Ready, vec![]),
    ];
    for (step, state, why, standing, can) in table {
        let run = run_at(step, state, why);
        assert_eq!(at(&run), (standing, step.to_string(), can));
    }

    let paused = |step, state, why| Run {
        paused: true,
        ..run_at(step, state, why)
    };
    let run = paused("code", Interrupted, Some(Why::Stopped));
    assert_eq!(
        at(&run),
        (Standing::Paused, "code".into(), vec!["continue"])
    );
    let run = paused("ready", Done, None);
    assert_eq!(at(&run), (Standing::Ready, "ready".into(), vec![]));
    // Its card is still the one to show when the task is done.
    let mut run = paused("approval", NeedsYou, Some(Why::Approval));
    assert_eq!(at(&run).0, Standing::NeedsYou);
    run.issue.status_category = "done".into();
    assert_eq!(
        (at(&run).0, at(&run).1),
        (Standing::Paused, "approval".into())
    );
    // Its agent was not told all: a question of its own is only answered.
    let mut run = run_at("code", NeedsYou, Some(Why::Question));
    assert_eq!(at(&run).2, ["pause"]);
    run.steps.get_mut("code").unwrap().owed = vec![Owed::GoOn];
    assert_eq!(at(&run).2, ["pause", "continue"]);
    // A new solution is read at the step that proposes it.
    let mut run = run_at("code", Working, None);
    run.offered = Some(solution("Two", &[]));
    assert_eq!(
        (at(&run).0, at(&run).1),
        (Standing::NeedsYou, "solution".into())
    );
}

#[test]
fn a_paused_pipeline_shows_the_step_that_matters() {
    use PipeState::{Done, Interrupted, Waiting, Working};
    // Whatever the order in the file.
    let mut run = run_at("code", Interrupted, Some(Why::Stopped));
    run.paused = true;
    run.scheme.steps.reverse();
    assert_eq!(at(&run).1, "code");
    // The card of an offer is only there.
    let whys = [
        (Interrupted, Some(Why::Stopped)),
        (Waiting, None),
        (Working, None),
        (Done, None),
    ];
    for (state, why) in whys {
        let mut run = run_at("code", state, why);
        run.offered = Some(solution("Two", &[]));
        run.paused = true;
        run.issue.status_category = "done".into();
        assert_eq!(at(&run).1, "solution", "{state:?}");
    }
}

#[test]
fn a_step_says_whether_it_needs_the_user() {
    use PipeState::{Interrupted, NeedsYou, Working};
    let needs = |state, why| now(&run_at("code", state, why)).steps["code"].needs_you;
    assert!(needs(NeedsYou, Some(Why::Question)));
    assert!(needs(Interrupted, Some(Why::Restarted)));
    assert!(!needs(Interrupted, Some(Why::Stopped)));
    assert!(!needs(Working, None));
}

#[test]
fn a_step_says_what_it_waits_for() {
    let waits = |run: &Run, step: &str| now(run).steps[step].waits_for;
    let mut run = run_at("solution", PipeState::Waiting, None);
    assert_eq!(waits(&run, "analysis"), None);
    assert_eq!(waits(&run, "solution"), Some(WaitsFor::Turn));
    assert_eq!(waits(&run, "code"), Some(WaitsFor::Before));
    run.paused = true;
    assert_eq!(waits(&run, "solution"), Some(WaitsFor::Continue));
    run.issue.status_category = "done".into();
    assert_eq!(waits(&run, "solution"), Some(WaitsFor::TaskDone));
    // What was approved is still made.
    let mut run = run_at("code", PipeState::Waiting, None);
    run.issue.status_category = "done".into();
    assert_eq!(waits(&run, "code"), Some(WaitsFor::Turn));

    let s = run.steps.get_mut("code").unwrap();
    s.state = PipeState::Working;
    (s.live.silent, s.live.turn_since) = (true, Some(7));
    let code = StepNow {
        can_loop: false,
        can_skip: false,
        can_settle: false,
        stage: None,
        turn_since: Some(7),
        silent: true,
        needs_you: false,
        waits_for: None,
        findings_to: None,
    };
    assert_eq!(now(&run).steps["code"], code);
}

#[test]
fn news_are_about_a_chat_the_user_may_be_watching() {
    let run = run_at("code", PipeState::Working, None);
    assert_eq!(chat_of(&run, "code"), Some("code"));
    // The solution is read there, and discussed.
    assert_eq!(chat_of(&run, "approval"), Some("solution"));
    // No chat says that all is done.
    assert_eq!(chat_of(&run, "ready"), None);
}

#[test]
fn the_most_urgent_comes_first() {
    use PipeState::{Done, NeedsYou, Waiting, Working};
    let mut silent = run_at("code", Working, None);
    silent.steps.get_mut("code").unwrap().live.silent = true;
    let runs = [
        run_at("code", Waiting, None),
        run_at("code", Working, None),
        run_at("code", Working, None),
        silent,
        run_at("ready", Done, None),
        run_at("approval", NeedsYou, Some(Why::Approval)),
    ];
    let mut runs = runs.to_vec();
    for (i, run) in runs.iter_mut().enumerate() {
        run.issue.key = format!("K-{i}");
    }
    let all = summaries(&runs);
    let keys: Vec<_> = all.iter().map(|s| s.issue.key.as_str()).collect();
    assert_eq!(keys, ["K-5", "K-4", "K-3", "K-1", "K-2", "K-0"]);
}

fn turn(st: &AppState, chat: &str, text: &str) {
    let started = Event::TurnStarted {
        chat: chat.into(),
        turn: 1,
    };
    st.pipelines.chat_event(chat, started);
    let end = TurnEnd::saying(chat, text);
    st.pipelines.chat_event(chat, Event::TurnEnded(end));
}

fn state(dir: &Path) -> Arc<AppState> {
    let st = Arc::new(AppState::for_tests(dir.join("wt")));
    st.pipelines.startup(Arc::new(Quiet));
    st.pipelines.prepare(&issue("K-1")).unwrap();
    until(&st, "the Architect", |run| {
        is(run, "solution", PipeState::Working)
    });
    st
}

#[test]
fn the_summary_says_what_the_card_needs() {
    let summed = |run: &Run| summary(run).unwrap().1;
    let decision = |id, reversible| Decision {
        id,
        question: format!("q{id}"),
        options: vec!["a".into(), "b".into()],
        recommended: Some(1),
        reversible,
        in_scope: true,
        why: String::new(),
    };
    let mut run = run_at("approval", PipeState::NeedsYou, Some(Why::Approval));
    let mut proposed = solution("One", &["api"]);
    proposed.decisions = Some(vec![decision(1, true), decision(2, false)]);
    let result = StepResult::Solution(proposed.clone());
    run.steps.get_mut("solution").unwrap().result = Some(result);
    let s = summed(&run);
    assert_eq!(s.decisions, Some(Decisions { all: 2, yours: 1 }));
    assert!(s.can_hand_over && !s.factory && !s.calls && s.shown);
    assert_eq!(hand_over_by(&run), Some(HandOverBy::Approval));
    let working = run_at("solution", PipeState::Working, None);
    assert_eq!(hand_over_by(&working), Some(HandOverBy::Rule));
    assert_eq!(s.agent, None);
    let mut done = run.clone();
    done.issue.status_category = "done".into();
    assert!(!summed(&done).can_hand_over);

    run.factory = Some(HandOver {
        at: 1,
        analysis_at: 1,
        hold: Some(Hold::Decisions),
        fixes: true,
    });
    let s = summed(&run);
    assert!(!s.can_hand_over && s.factory && s.calls);
    assert_eq!(hand_over_by(&run), None);
    assert_eq!(s.asks.as_deref(), Some("1 decision is yours"));

    let mut run = run_at("code", PipeState::Working, None);
    run.approved = Some(proposed);
    let s = summed(&run);
    assert!(!s.can_hand_over && !s.calls);
    assert_eq!((s.decisions, s.asks), (None, None));
    assert_eq!(s.agent.as_deref(), Some("Implementer"));
}

#[test]
fn an_offer_tells_what_is_carried_over() {
    let decision = |question: &str| Decision {
        id: 1,
        question: question.into(),
        options: vec!["a".into(), "b".into()],
        recommended: Some(1),
        reversible: true,
        in_scope: true,
        why: String::new(),
    };
    let deciding = |question| Solution {
        decisions: Some(vec![decision(question)]),
        ..solution("One", &[])
    };
    let mut run = run_at("code", PipeState::Working, None);
    run.approved = Some(deciding("q"));
    run.choices = vec![Choice {
        decision: 1,
        option: 2,
        by_user: true,
    }];
    let shown = |run: &Run| view(Some(run.clone()), None, None, |_| Vec::new()).carried;
    assert_eq!(shown(&run), None);
    run.offered = Some(deciding("q"));
    let pick = Pick {
        decision: 1,
        option: 2,
    };
    assert_eq!(shown(&run).unwrap().picks, [pick]);
    run.offered = Some(deciding("other"));
    assert_eq!(shown(&run).unwrap().lost, ["q: b"]);
}

#[test]
fn ready_is_listed_until_it_is_looked_at() {
    let tmp = tempfile::tempdir().unwrap();
    let st = state(tmp.path());
    let listed = || {
        let all = summaries(&st.pipelines.all());
        let all = all.into_iter().map(|s| (s.label, s.shown));
        all.collect::<Vec<_>>()
    };
    let look = || look(&st, &nowhere(), &tmp.path().join("no.toml"), "K-1").unwrap();
    turn(&st, "solution", SOLUTION);
    until(&st, "the approval", |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    look();
    let approved = Event::Approved {
        version: 1,
        places: Vec::new(),
        picks: Vec::new(),
    };
    st.pipelines.ask("K-1", approved).unwrap();
    until(&st, "the code", |run| is(run, "code", PipeState::Working));
    turn(&st, "code", CODE);
    until(&st, "ready", Run::is_ready);
    assert_eq!(listed(), [("ready".into(), true)]);
    assert!(look().run.is_some());
    until(&st, "a look", |run| run.seen);
    assert_eq!(listed(), [("ready".into(), false)]);
    st.pipelines.shutdown();
}

#[test]
fn a_task_is_told_why_it_cannot_start() {
    let tmp = tempfile::tempdir().unwrap();
    let st = AppState::for_tests(tmp.path().join("wt"));
    let agents = AgentStore::new(tmp.path().join("agents"));
    let scheme = tmp.path().join("pipeline.toml");
    let why = || {
        let view = look(&st, &agents, &scheme, "K-1").unwrap();
        view.can_start.unwrap_or_default()
    };
    assert!(why().contains("analysed first"));
    st.analysis.store().write_result("K-1", "# x").unwrap();
    assert_eq!(why(), "");
    std::fs::create_dir(tmp.path().join("agents")).unwrap();
    std::fs::write(tmp.path().join("agents/architect.md"), "x").unwrap();
    assert!(why().contains("`solution`") && why().contains("architect.md"));
    agents.reset("architect").unwrap();
    std::fs::write(&scheme, "steps = 1").unwrap();
    assert!(why().contains("pipeline.toml"), "{}", why());
    std::fs::remove_file(&scheme).unwrap();
    let mut done = issue("K-1");
    done.status_category = "done".into();
    *lock(&st.board) = vec![done];
    assert_eq!(why(), DONE);
    assert!(look(&st, &agents, &scheme, "../K-1").is_err());
}

#[test]
fn worktrees_by_rule_need_the_analysis_of_the_task_as_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let api = tmp.path().join("root/api");
    std::fs::create_dir_all(&api).unwrap();
    git(&api, &["init", "-q", "-b", "main"]);
    git(&api, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let trees = tmp.path().join("trees");
    let mut st = AppState::for_tests(trees.clone());
    let store = Store::new(tmp.path().join("analysis"));
    st.analysis = Arc::new(Runner::new(store, trees.clone()));
    lock(&st.config).repo_root = Some(tmp.path().join("root"));
    let make = |state: AnalysisState| {
        st.analysis.store().save(&state).unwrap();
        make_by_rule(&st, "K-1", &solution("One", &["api"]).repos)
    };
    let picked = AnalysisState {
        status: Status::Done,
        repos: vec![RepoMeta {
            name: "api".into(),
            ..RepoMeta::default()
        }],
        ..AnalysisState::new("K-1")
    };
    let names = vec!["api".to_string()];
    assert_eq!(
        make(AnalysisState {
            status: Status::Done,
            ..AnalysisState::new("K-1")
        }),
        Err(Hold::Repos { names })
    );
    for older in [
        AnalysisState {
            outdated: true,
            ..picked.clone()
        },
        AnalysisState {
            status: Status::Queued,
            ..picked.clone()
        },
    ] {
        assert_eq!(make(older), Err(Hold::TaskChanged));
    }
    assert!(!trees.exists());
    let places = make(picked.clone()).unwrap();
    assert_eq!(places[0].path, trees.join("K-1/api"));
    // What is there now may be the user's.
    let Err(Hold::Worktree { repo, .. }) = make(picked) else {
        panic!("made twice");
    };
    assert_eq!(repo.as_deref(), Some("api"));
}

#[test]
fn a_second_jirmux_leaves_the_pipelines_alone() {
    /// Notes whose turns were given back.
    struct Second(Mutex<Vec<(String, bool)>>);
    impl World for Second {
        fn config(&self) -> PipelineConfig {
            Quiet.config()
        }
        fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
            Quiet.plan(kind)
        }
        fn analysis(&self, key: &str) -> Option<(i64, PathBuf)> {
            Quiet.analysis(key)
        }
        fn start_chat(&self, _: &Issue, _: &PipeStep, _: &Agent) -> Result<String, String> {
            panic!("a chat was started")
        }
        fn send(&self, _: &str, _: &Issue, _: &str) -> Result<Taken, ChatError> {
            panic!("a message was sent")
        }
        fn stop_chat(&self, _: &str) -> u64 {
            0
        }
        fn unheard(&self, chat: &str, failed: bool) {
            lock(&self.0).push((chat.into(), failed));
        }
        fn quiet_for(&self, _: &str) -> Option<manager::Quiet> {
            None
        }
        fn make_places(&self, _: &str, _: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
            panic!("worktrees were made")
        }
        fn review(
            &self,
            _: &str,
            _: &Job,
            _: &Cancel,
            _: &dyn Fn(&str),
        ) -> Result<Report, Failure> {
            unreachable!()
        }
        fn command(&self, _: &str, _: &Task, _: &Cancel) -> Result<CommandRun, Broken> {
            unreachable!()
        }
        fn changed(&self, _: &str) {}
        fn notify(&self, _: &Issue, _: News, _: &str) {}
        fn now(&self) -> i64 {
            10
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let (file, runs) = (tmp.path().join("pipeline.lock"), tmp.path().join("runs"));
    let mut run = run_at("code", PipeState::Working, None);
    run.approved = Some(solution("One", &[]));
    RunStore::new(runs.clone()).save(&run).unwrap();
    let saved = || std::fs::read(runs.join("K-1/run.json")).unwrap();
    let before = saved();
    let other = lock_alone(&file, Duration::ZERO).unwrap();

    let mut st = AppState::for_tests(tmp.path().join("wt"));
    st.pipelines = Pipelines::new(RunStore::new(runs.clone()));
    st.analysis.store().write_result("K-1", "# x").unwrap();
    let world = Arc::new(Second(Mutex::default()));
    let pipes = &st.pipelines;
    load_alone(pipes, world.clone(), &file, Duration::ZERO);
    let elsewhere = |told: String| assert!(told.contains("Another jirmux"), "{told}");
    elsewhere(pipes.ask("K-1", Event::Continue).unwrap_err());
    elsewhere(pipes.prepare(&issue("K-2")).unwrap_err());
    elsewhere(pipes.close("K-1").unwrap_err().message);
    let trees = tmp.path().join("wt");
    elsewhere(
        pipes
            .approve("K-1", 1, &[], &[], None, &trees)
            .unwrap_err()
            .message,
    );
    let added = pipes.add_repos("K-1", "code", &[], None, &trees);
    elsewhere(added.unwrap_err().message);
    let view = look(&st, &nowhere(), Path::new("/no.toml"), "K-1").unwrap();
    assert_eq!((view.run, view.error), (None, None));
    elsewhere(view.can_start.unwrap());
    // Nothing starts by itself, and a turn in an agent's chat is told.
    pipes.observe(&[issue("K-2")]);
    pipes.analysis_done("K-2");
    for (chat, stopped) in [("stopped", true), ("ended", false)] {
        let end = TurnEnd {
            chat: chat.into(),
            stopped,
            ..TurnEnd::default()
        };
        pipes.chat_event(chat, Event::TurnEnded(end));
    }
    for _ in 0..500 {
        if !lock(&world.0).is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(*lock(&world.0), [("ended".to_string(), false)]);
    assert!(pipes.keys().is_empty());
    assert_eq!(saved(), before);
    assert!(!runs.join("K-2").exists());
    pipes.shutdown();
    elsewhere(lock_alone(&file, Duration::ZERO).unwrap_err());

    // Alone it holds the file as long as it lives.
    drop(other);
    let pipes = Pipelines::new(RunStore::new(runs.clone()));
    // A process that another test is starting has the file open for a moment.
    load_alone(&pipes, Arc::new(Quiet), &file, Duration::from_secs(5));
    pipes.ask("K-1", Event::Pause).unwrap();
    elsewhere(lock_alone(&file, Duration::ZERO).unwrap_err());
    pipes.shutdown();
}

#[test]
fn an_approved_solution_is_not_started_over() {
    let tmp = tempfile::tempdir().unwrap();
    let st = state(tmp.path());
    turn(&st, "solution", SOLUTION);
    until(&st, "the approval", |run| {
        is(run, "approval", PipeState::NeedsYou)
    });
    let approved = Event::Approved {
        version: 1,
        places: Vec::new(),
        picks: Vec::new(),
    };
    st.pipelines.ask("K-1", approved).unwrap();
    let why = why_not(&st, &nowhere(), Path::new("/no.toml"), "K-1");
    assert_eq!(why.unwrap(), "The solution is already approved");
    st.pipelines.shutdown();
}

#[test]
fn cards_are_made_only_when_the_user_is_asked() {
    let show = |run: &Run| {
        let mut names = Vec::new();
        let view = view(Some(run.clone()), None, None, |wanted| {
            names = wanted.iter().map(|w| w.name.clone()).collect();
            let card = PlaceCard {
                repo: "x".into(),
                why: String::new(),
                state: PlaceState::There { trees: Vec::new() },
            };
            vec![card]
        });
        assert_eq!(view.cards.is_empty(), names.is_empty());
        (view, names)
    };
    let proposed = |run: &mut Run, s: Solution| {
        let step = run.steps.get_mut("solution").unwrap();
        step.result = Some(StepResult::Solution(s));
    };
    let mut run = run_at("solution", PipeState::Working, None);
    let text = "One <script>x</script> <!-- and more -->";
    proposed(&mut run, solution(text, &["api"]));
    let (view, names) = show(&run);
    assert!(names.is_empty());
    let html = view.solution_html.unwrap();
    assert!(html.contains("One") && !html.contains("<script"), "{html}");
    // The approved text is sent as it is: all of it has to be seen.
    assert!(html.contains("&lt;!-- and more --&gt;"), "{html}");

    let mut run = run_at("approval", PipeState::NeedsYou, Some(Why::Approval));
    proposed(&mut run, solution("One", &["api", "web"]));
    assert_eq!(show(&run).1, ["api", "web"]);

    // While the code is written nobody is asked, then for one more
    // repository and about a new solution at once.
    let mut run = run_at("code", PipeState::Working, None);
    run.approved = Some(solution("One", &["api"]));
    proposed(&mut run, solution("Two", &["api", "web"]));
    run.places = vec![Place {
        repo: "api".into(),
        path: "/w/api".into(),
        start: "c".into(),
    }];
    let (view, names) = show(&run);
    assert!(names.is_empty());
    assert!(view.solution_html.unwrap().contains("One"));
    run.offered = Some(solution("Two Vec<Order>", &["api", "web"]));
    let repos = solution("", &["web", "docs"]).repos;
    let code = run.steps.get_mut("code").unwrap();
    (code.state, code.why) = (PipeState::NeedsYou, Some(Why::Repos { repos }));
    let (view, names) = show(&run);
    assert_eq!(names, ["web", "docs"]);
    assert!(view.offered_html.unwrap().contains("Vec&lt;Order&gt;"));

    let text = "**Fine** <!-- not -->".into();
    run.steps.get_mut("code").unwrap().result = Some(StepResult::Text { text });
    let html = show(&run).0.text_html;
    assert!(html["code"].contains("<strong>Fine</strong>"));
    assert!(html["code"].contains("&lt;!-- not --&gt;"));
}

#[test]
fn the_last_analysis_stays_while_a_new_one_is_made() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(tmp.path().into());
    let mut analysis = AnalysisState::new("K-1");
    store.save(&analysis).unwrap();
    assert_eq!(last_analysis(&store, "K-1"), None);
    store.write_result("K-1", "# x").unwrap();
    let (at, path) = last_analysis(&store, "K-1").unwrap();
    assert!((chrono::Utc::now().timestamp() - at).abs() < 60);
    assert_eq!(path, store.result_path("K-1"));
    analysis.begin_run(at + 5);
    store.save(&analysis).unwrap();
    assert_eq!(last_analysis(&store, "K-1"), Some((at, path.clone())));
    std::fs::remove_file(path).unwrap();
    assert_eq!(last_analysis(&store, "K-1"), None);
}

#[test]
fn a_chat_is_told_the_access_of_its_step() {
    let (scheme, mut agents) = Quiet.plan(TaskKind::Other).unwrap();
    let step = scheme.step("code").unwrap();
    let agent = agents.iter_mut().find(|a| a.id == "implementer").unwrap();
    let edits = agent_chat(&issue("K-1"), step, agent, &[]).unwrap();
    assert_eq!((edits.key.as_str(), edits.title.as_str()), ("K-1", "Code"));
    assert_eq!(edits.access, Access::Edit);
    // The worker gives it the lowered one.
    agent.access = Access::Read;
    let reads = agent_chat(&issue("K-1"), step, agent, &[]).unwrap();
    assert_eq!(reads.access, Access::Read);
    assert_eq!(reads.note, prompts::note(agent, &[], ResultKind::Code));
    assert_ne!(reads.note, edits.note);
    let approval = scheme.step("approval").unwrap();
    assert!(agent_chat(&issue("K-1"), approval, agent, &[]).is_err());
    // Only the Analyst may use git in every repository.
    for (kind, step, all) in [
        (TaskKind::Other, "solution", false),
        (TaskKind::Other, "code", false),
        (TaskKind::Analytics, "research", true),
    ] {
        let (scheme, agents) = Quiet.plan(kind).unwrap();
        let agent = scheme.agent_of(step, &agents).unwrap();
        let step = scheme.step(step).unwrap();
        let chat = agent_chat(&issue("K-1"), step, agent, &[]).unwrap();
        assert_eq!(chat.all_repos, all);
    }
}

#[test]
fn an_agent_is_saved_only_over_the_one_it_was_made_from() {
    let tmp = tempfile::tempdir().unwrap();
    let agents = AgentStore::new(tmp.path().join("agents"));
    let refused = |agent: &Agent, was: &Agent| {
        let e = save_over(&agents, agent, was).unwrap_err();
        assert_eq!(e.code, "agent_changed");
    };
    let named = |agent: &Agent, name: &str| Agent {
        name: name.into(),
        ..agent.clone()
    };
    // A built-in one without a file, then with one.
    let original = agents.get("implementer").unwrap();
    let first = named(&original, "First");
    save_over(&agents, &first, &original).unwrap();
    save_over(&agents, &named(&first, "Second"), &first).unwrap();
    refused(&named(&first, "Third"), &first);

    // By hand: less access. It stays.
    let by_hand = Agent {
        access: Access::Read,
        ..agents.get("implementer").unwrap()
    };
    agents.save(&by_hand).unwrap();
    refused(&first, &named(&first, "Second"));
    assert_eq!(agents.get("implementer"), Ok(by_hand.clone()));

    // Broken by hand, and gone.
    let file = tmp.path().join("agents/implementer.md");
    std::fs::write(&file, "half a").unwrap();
    refused(&first, &by_hand);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "half a");
    let own = new_agent(&agents, "Own").unwrap();
    agents.delete("own").unwrap();
    refused(&named(&own, "Other"), &own);
    assert!(agents.get("own").is_err());

    // What cannot be saved is told as such.
    let was = agents.get("architect").unwrap();
    let e = save_over(&agents, &named(&was, " "), &was).unwrap_err();
    assert_eq!(e.code, "error");
}

#[test]
fn an_agent_in_use_is_not_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let agents = AgentStore::new(tmp.path().join("agents"));
    let path = tmp.path().join("pipeline.toml");
    let agent = new_agent(&agents, " My helper ").unwrap();
    assert_eq!(
        (agent.id.as_str(), agent.name.as_str()),
        ("my-helper", "My helper")
    );
    assert_eq!(agents.get("my-helper").unwrap(), agent);
    assert!(new_agent(&agents, " ").is_err());

    let mut scheme = Scheme::default_scheme();
    for step in &mut scheme.steps {
        if let PipeKind::Agent { agent, result, .. } = &mut step.kind
            && *result == ResultKind::Solution
        {
            *agent = "my-helper".into();
        }
    }
    std::fs::write(&path, toml::to_string(&scheme).unwrap()).unwrap();
    assert!(plan(&agents, &path, TaskKind::Other).is_ok());
    let e = delete_unused(&agents, &path, "my-helper").unwrap_err();
    assert!(e.contains("Solution"), "{e}");
    std::fs::write(&path, "steps = 1").unwrap();
    let e = delete_unused(&agents, &path, "my-helper").unwrap_err();
    assert!(e.contains("pipeline.toml"), "{e}");
    assert!(agents.get("my-helper").is_ok());
    std::fs::remove_file(&path).unwrap();
    delete_unused(&agents, &path, "my-helper").unwrap();
    assert!(agents.get("my-helper").is_err());
    assert!(delete_unused(&agents, &path, "../x").is_err());
}

#[test]
fn a_scheme_is_shown_with_what_is_wrong() {
    let tmp = tempfile::tempdir().unwrap();
    let agents = AgentStore::new(tmp.path().join("agents"));
    let path = tmp.path().join("pipeline.toml");
    let mut scheme = Scheme::default_scheme();
    scheme.steps.retain(|s| s.id != "ready");
    std::fs::write(&path, toml::to_string(&scheme).unwrap()).unwrap();
    let (read, error) = read_plan(&agents, &path, TaskKind::Other).unwrap_err();
    assert_eq!(read, Some(scheme));
    assert!(error.message.contains("no Ready"));
    std::fs::write(&path, "nonsense").unwrap();
    assert_eq!(
        read_plan(&agents, &path, TaskKind::Other).unwrap_err().0,
        None
    );
}

#[test]
fn at_the_start_all_are_told_and_a_missed_analysis_too() {
    /// Tells whose pipeline changed.
    struct Told(std::sync::Mutex<Vec<String>>);
    impl World for Told {
        fn config(&self) -> PipelineConfig {
            Quiet.config()
        }
        fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
            Quiet.plan(kind)
        }
        fn analysis(&self, _: &str) -> Option<(i64, PathBuf)> {
            Some((50, "/a.md".into()))
        }
        fn start_chat(&self, i: &Issue, s: &PipeStep, a: &Agent) -> Result<String, String> {
            Quiet.start_chat(i, s, a)
        }
        fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError> {
            Quiet.send(chat, issue, text)
        }
        fn stop_chat(&self, _: &str) -> u64 {
            0
        }
        fn unheard(&self, _: &str, _: bool) {}
        fn quiet_for(&self, _: &str) -> Option<manager::Quiet> {
            None
        }
        fn make_places(&self, _: &str, _: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
            panic!("worktrees were made")
        }
        fn review(
            &self,
            _: &str,
            _: &Job,
            _: &Cancel,
            _: &dyn Fn(&str),
        ) -> Result<Report, Failure> {
            unreachable!()
        }
        fn command(&self, _: &str, _: &Task, _: &Cancel) -> Result<CommandRun, Broken> {
            unreachable!()
        }
        fn changed(&self, key: &str) {
            lock(&self.0).push(key.into());
        }
        fn notify(&self, _: &Issue, _: News, _: &str) {}
        fn now(&self) -> i64 {
            10
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let store = RunStore::new(tmp.path().into());
    for (key, analysis_at) in [("K-1", 5), ("K-2", 50)] {
        let mut run = run_at("code", PipeState::NeedsYou, Some(Why::Question));
        run.issue.key = key.into();
        run.analysis_at = analysis_at;
        run.approved = Some(solution("One", &[]));
        store.save(&run).unwrap();
    }
    std::fs::create_dir(tmp.path().join("K-3")).unwrap();
    std::fs::write(tmp.path().join("K-3/run.json"), "{").unwrap();

    let pipes = Pipelines::new(store);
    let world = Arc::new(Told(Default::default()));
    load(&pipes, world.clone());
    // Answered after all that was posted at the start.
    pipes.ask("K-1", Event::Pause).unwrap();
    for key in ["K-1", "K-2", "K-3"] {
        assert!(lock(&world.0).iter().any(|k| k == key), "{key}");
    }
    // Made while jirmux quit.
    assert!(pipes.run("K-1").unwrap().task_changed);
    assert!(!pipes.run("K-2").unwrap().task_changed);
    assert!(pipes.run("K-3").is_none() && pipes.error("K-3").is_some());
    pipes.shutdown();
}
