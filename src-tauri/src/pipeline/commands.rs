//! The pipelines in the app: what the UI is shown of them, its commands, and
//! the `World` the worker acts on.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use ts_rs::TS;

use super::agents::{self, Access, Agent, AgentEntry, AgentStore, Skill};
use super::command_step::{self, Broken, CommandRun, Task};
use super::engine::{Event, News, PipeState, Place, Run, StepRun, WaitsFor, Why};
use super::factory::{self, Carried, Hold, Pick};
use super::findings::Report;
use super::fixing::{LoopHold, ROUNDS};
use super::inbox::{self, Inbox};
use super::places::{self, PlaceCard, PlaceChoice};
use super::prompts;
use super::result::{ResearchPoint, StepResult, WantedRepo};
use super::revmux::{self, Failure, Job, Reviewer};
use super::runner::{self, APPROVED, NOT_ANALYSED, Pipelines, World};
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme, SchemeError};
use super::store::lock_alone;
use crate::analysis::agent::{CLAUDE_NOT_FOUND, Cancel};
use crate::analysis::render::{to_full_html, to_shown_html};
use crate::analysis::store::Store;
use crate::analysis::wiki::to_wiki;
use crate::chat::agent::AgentChat;
use crate::chat::commands::{Chats, SharedChats, check_start};
use crate::chat::manager::{ChatError, ChatState, Manager, Quiet, Taken};
use crate::chat::model::ModelChoice;
use crate::chat::notify;
use crate::commands::{AppState, CmdError, Shared, blocking, safe_component, update_shared};
use crate::config::{self, PipelineConfig, lock};
use crate::jira::{Issue, TaskKind};
use crate::launch::find_claude;

/// At most so many tasks or architects at once.
const MOST_AT_ONCE: u32 = 9;

/// For how long the last jirmux may still be quitting.
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// Where the tab has To factory.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HandOverBy {
    /// A button of its own: the rule looks at the solution.
    Rule,
    /// On the card of the solution, which it approves as the user has it there.
    Approval,
}

/// A research as it is shown and copied.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ResearchView {
    pub points: Vec<ResearchPoint>,
    pub text_html: String,
    pub summary_html: String,
    /// In the markup of Jira.
    pub summary_wiki: String,
}

/// A plan for the stand as it is shown and copied.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct StandView {
    pub html: String,
    /// In the markup of Jira.
    pub wiki: String,
}

/// What the Factory tab shows of a task.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PipelineView {
    pub run: Option<Run>,
    /// What `run` does; there whenever it is.
    pub now: Option<Now>,
    /// The approved solution, or else the last one proposed.
    pub solution_html: Option<String>,
    pub offered_html: Option<String>,
    /// What of the user's choices the offered solution keeps.
    pub carried: Option<Carried>,
    /// Why the solution to approve was not accepted by rule.
    pub hold: Option<Hold>,
    /// The last research, accepted or not.
    pub research: Option<ResearchView>,
    /// The plans for the stand, by step: as planned, and as compared with the code.
    pub stand: BTreeMap<String, StandView>,
    /// The task is of another kind than the steps of `run`: it has to be made anew.
    pub other_kind: bool,
    /// The results that are text, by step.
    pub text_html: BTreeMap<String, String>,
    /// The repositories the user is asked about and the run has no worktree of:
    /// those of the solution to approve or offered, and those a step asks for.
    /// Both may wait at once; which are whose is told by the names there.
    pub cards: Vec<PlaceCard>,
    /// The repositories of a ready run with other commits than those checked.
    pub moved: Vec<String>,
    pub error: Option<String>,
    /// Why it cannot be started, or started over; `None` when it can.
    pub can_start: Option<String>,
    pub hand_over: Option<HandOverBy>,
}

/// What a pipeline does or waits for, and what the user can do about it.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Now {
    pub standing: Standing,
    /// The step to show until the user chooses one.
    pub step: String,
    pub can_pause: bool,
    pub can_continue: bool,
    pub can_stop: bool,
    pub steps: BTreeMap<String, StepNow>,
    /// So many rounds the loop has.
    pub max_rounds: u32,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct StepNow {
    /// Since when a turn runs: not in `StepRun.worked` yet.
    #[ts(type = "number | null")]
    pub turn_since: Option<i64>,
    /// At work, and not heard of for long.
    pub silent: bool,
    pub needs_you: bool,
    pub waits_for: Option<WaitsFor>,
    /// The agent that what the step has found would be sent to.
    pub findings_to: Option<String>,
    /// The user may say what becomes of the disputed findings.
    pub can_settle: bool,
    /// The user may let the loop go on.
    pub can_loop: bool,
    /// The user may go on without this step.
    pub can_skip: bool,
    /// Where the review or the command is now: the repository, and the stage as revmux
    /// names it. A command has no stages.
    pub stage: Option<(String, Option<String>)>,
}

/// The first that is true of any step.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Standing {
    NeedsYou,
    Working,
    Ready,
    Paused,
    Interrupted,
    Waiting,
}

/// A pipeline among those of all tasks.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PipelineSummary {
    pub issue: Issue,
    /// The name of the step it is about.
    pub step: String,
    pub state: ChatState,
    pub label: String,
    /// Of the step; the Architect's when a solution waits for the user, the
    /// Analyst's when a research does.
    pub chat: Option<String>,
    /// When the turn that runs began, else when the step ended or began; `None`
    /// for a silent step, whose time tells nothing.
    #[ts(type = "number | null")]
    pub since: Option<i64>,
    /// The agent of the step.
    pub agent: Option<String>,
    /// Handed over.
    pub factory: bool,
    pub can_hand_over: bool,
    pub solution_version: u32,
    /// It counts as waiting for the user: one that is neither handed over nor
    /// approved holds no work.
    pub calls: bool,
    /// What the user is asked, in the words of the Inbox.
    pub asks: Option<String>,
    /// Not when it is ready and was looked at.
    pub shown: bool,
    /// It ends in analytics, not in code.
    pub research: bool,
    /// Its steps are not for the task as it is now: To factory makes
    /// it anew, or Start over once it was handed over.
    pub other_kind: bool,
    /// Those of a solution that is not approved yet.
    pub decisions: Option<Decisions>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[ts(export)]
pub struct Decisions {
    pub all: u32,
    /// Those that are not clear.
    pub yours: u32,
}

/// The scheme new pipelines start with.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PipelineScheme {
    /// `None` when the file cannot be read as one.
    pub scheme: Option<Scheme>,
    /// Why it cannot be run.
    pub error: Option<SchemeError>,
}

// ---- plain, Tauri-free logic ----

impl Standing {
    /// As one of the states of a chat.
    fn as_chat(self) -> ChatState {
        match self {
            Standing::NeedsYou => ChatState::NeedsYou,
            Standing::Working => ChatState::Working,
            Standing::Ready => ChatState::Finished,
            Standing::Paused | Standing::Interrupted | Standing::Waiting => ChatState::NotRunning,
        }
    }
}

/// A step and what it does or waits for.
struct Stands<'a> {
    step: &'a PipeStep,
    run: &'a StepRun,
    how: Standing,
    label: String,
}

impl Stands<'_> {
    /// The most urgent last. What stands or is silent comes before the others of
    /// the same state.
    fn order(&self) -> (ChatState, bool) {
        let first = match self.how {
            Standing::Paused | Standing::Interrupted => true,
            Standing::Working => self.run.is_silent(),
            _ => false,
        };
        (self.how.as_chat(), first)
    }
}

const PAUSED: &str = "paused";
pub(super) const NEW_SOLUTION: &str = "new solution";

/// What the user has to do about a step that does not go on by itself.
pub(super) fn word(why: Option<&Why>) -> &'static str {
    match why {
        Some(Why::Approval) => "approve the solution",
        Some(Why::Question) => "question",
        Some(Why::Repos { .. }) => "another repository",
        Some(Why::Tests) => "tests to look at",
        Some(Why::Findings) => "findings of the review",
        Some(Why::Command) => "a command has failed",
        Some(Why::Stand) => "the code differs from the solution",
        Some(Why::NoRevmux) => "revmux is not installed",
        Some(Why::NoTokens) => "review tokens used up",
        Some(Why::Loop { hold }) => match hold {
            LoopHold::Rounds => "its fixes are used up",
            LoopHold::NoCommit | LoopHold::NoProgress => "no progress",
            LoopHold::TaskChanged => "the task has changed",
        },
        Some(Why::StoredData { .. }) => "the code changes stored data",
        Some(Why::Stopped | Why::Restarted | Why::Limit { .. }) => "interrupted",
        Some(Why::Failed { .. } | Why::NoBlock | Why::ChatDeleted) | None => "failed",
    }
}

/// `word`, of what the run asks about.
pub(super) fn word_of(run: &Run, why: Option<&Why>) -> &'static str {
    match why {
        Some(Why::Approval) if run.is_other_kind() => "the kind of the task has changed",
        Some(Why::Approval) if run.research_step().is_some() => "research to discuss",
        why => word(why),
    }
}

fn stands<'a>(run: &Run, step: &'a PipeStep, s: &'a StepRun) -> Option<Stands<'a>> {
    let named = || {
        // Until the user hands it over, a solution is only prepared.
        let what = if run.counts_for_user() {
            "factory"
        } else {
            "preparing"
        };
        format!("{what}: {}", step.name.to_lowercase())
    };
    let why = || word_of(run, s.why.as_ref()).to_string();
    let (how, label) = match s.state {
        PipeState::NeedsYou => (Standing::NeedsYou, why()),
        // It waits for Continue; what the user stopped, and a limit, do not
        // call them.
        PipeState::Interrupted if s.why == Some(Why::Restarted) && !run.paused => {
            (Standing::NeedsYou, why())
        }
        PipeState::Interrupted | PipeState::Waiting | PipeState::Found if run.paused => {
            (Standing::Paused, PAUSED.into())
        }
        PipeState::Interrupted => (Standing::Interrupted, why()),
        PipeState::Working if s.is_silent() => (Standing::Working, "silent".into()),
        // Another check is still to come.
        PipeState::Working | PipeState::Found => (Standing::Working, named()),
        PipeState::Waiting => (Standing::Waiting, named()),
        PipeState::Done if step.kind == PipeKind::Ready => (Standing::Ready, "ready".into()),
        PipeState::Done => return None,
    };
    Some(Stands {
        step,
        run: s,
        how,
        label,
    })
}

/// The most urgent of its steps, the first of equal ones.
fn most_urgent(run: &Run) -> Option<Stands<'_>> {
    let steps = run.scheme.steps.iter();
    let steps = steps.filter_map(|step| stands(run, step, run.steps.get(&step.id)?));
    let offer = run.offered.as_ref().and_then(|_| run.solution_step());
    let offer = offer.map(|(step, s)| Stands {
        step,
        run: s,
        how: Standing::NeedsYou,
        label: NEW_SOLUTION.into(),
    });
    // What a paused pipeline of a done task asks for, nobody needs any more.
    let over = run.paused && run.issue.is_done();
    let all = steps.chain(offer).map(|s| match s.how {
        Standing::NeedsYou if over => Stands {
            how: Standing::Paused,
            label: PAUSED.into(),
            ..s
        },
        _ => s,
    });
    // Of what is paused, what the user stopped is more than what waits.
    all.min_by_key(|s| Reverse((s.order(), s.run.state == PipeState::Interrupted)))
}

pub(super) fn now(run: &Run) -> Now {
    let urgent = most_urgent(run);
    let first = || run.scheme.steps.first().map(|s| s.id.clone());
    let steps = run.scheme.steps.iter().filter_map(|step| {
        let id = &step.id;
        let s = run.steps.get(id)?;
        let how = stands(run, step, s).map(|s| s.how);
        let now = StepNow {
            turn_since: s.live.turn_since,
            silent: s.is_silent(),
            needs_you: how == Some(Standing::NeedsYou),
            waits_for: run.waits_for(id),
            findings_to: run.findings_to(id).map(String::from),
            can_settle: run.can_settle_at(id),
            can_loop: run.can_loop_on(id),
            can_skip: run.can_skip(id),
            stage: s.live.stage.clone(),
        };
        Some((id.clone(), now))
    });
    let steps: BTreeMap<String, StepNow> = steps.collect();
    // What asks is shown also when nobody needs it any more, as in a paused
    // pipeline of a done task.
    let mut ids = run.scheme.steps.iter().map(|s| &s.id);
    let asks = ids.find(|id| steps.get(*id).is_some_and(|s| s.needs_you));
    let offer = run.offered.as_ref().and_then(|_| run.solution_step());
    let step = asks
        .cloned()
        .or(offer.map(|(step, _)| step.id.clone()))
        .or(urgent.as_ref().map(|s| s.step.id.clone()));
    Now {
        standing: urgent.map_or(Standing::Waiting, |s| s.how),
        step: step.or_else(first).unwrap_or_default(),
        can_pause: run.can_pause(),
        can_continue: run.can_continue(),
        // A discussion alone is stopped in its chat.
        can_stop: run.is_at_work(),
        steps,
        max_rounds: ROUNDS,
    }
}

fn can_hand_over(run: &Run) -> bool {
    !run.counts_for_user() && !run.issue.is_done() && !run.is_ready()
}

fn hand_over_by(run: &Run) -> Option<HandOverBy> {
    // One of another kind is made anew instead.
    if !run.is_other_kind() && !run.counts_for_user() && run.open_approval().is_some() {
        Some(HandOverBy::Approval)
    } else {
        can_hand_over(run).then_some(HandOverBy::Rule)
    }
}

fn decisions(run: &Run) -> Option<Decisions> {
    let solution = run
        .proposed()
        .filter(|_| run.approved.is_none() && !run.is_other_kind())?;
    let all = solution.decisions.as_ref()?;
    Some(Decisions {
        all: all.len() as u32,
        yours: solution.yours() as u32,
    })
}

fn summary(run: &Run) -> Option<(bool, PipelineSummary)> {
    let asks = inbox::asks(run, &now(run));
    let now = most_urgent(run)?;
    let chat = chat_of(run, &now.step.id).map(String::from);
    let (state, first) = now.order();
    let s = now.run;
    let since = s.live.turn_since.or(s.finished_at).or(s.started_at);
    let summary = PipelineSummary {
        issue: run.issue.clone(),
        step: now.step.name.clone(),
        state,
        label: now.label,
        chat,
        since: since.filter(|_| !s.is_silent()),
        agent: inbox::who(run, &now.step.id),
        factory: run.factory.is_some(),
        can_hand_over: can_hand_over(run),
        solution_version: run.solution_version,
        calls: run.counts_for_user() && state != ChatState::Working,
        asks,
        shown: !(run.is_ready() && run.seen && run.offered.is_none()),
        research: run.research_step().is_some(),
        other_kind: run.is_other_kind(),
        decisions: decisions(run),
    };
    Some((first, summary))
}

/// The most urgent first; of equal ones, by key.
fn summaries(runs: &[Run]) -> Vec<PipelineSummary> {
    let mut all: Vec<_> = runs.iter().filter_map(summary).collect();
    all.sort_by_cached_key(|(first, s)| (Reverse((s.state, *first)), s.issue.key.clone()));
    all.into_iter().map(|(_, s)| s).collect()
}

/// Where the user sees what a step does; for the approval, the chat whose
/// result the user approves.
fn chat_of<'a>(run: &'a Run, step: &str) -> Option<&'a str> {
    let s = match run.scheme.step(step)?.kind {
        PipeKind::Approval => run.proposal_step()?.1,
        _ => run.steps.get(step)?,
    };
    s.chat.as_deref()
}

/// What the news `NeedsYou` and `Approval` about a step are called.
fn news_label(run: &Run, step: &str) -> &'static str {
    match run.steps.get(step) {
        Some(s) if s.state == PipeState::NeedsYou => word_of(run, s.why.as_ref()),
        _ if run.offered.is_some() => NEW_SOLUTION,
        s => word(s.and_then(|s| s.why.as_ref())),
    }
}

/// The repositories the user is asked about, once each, without those the run
/// has.
fn asked(run: &Run) -> Vec<WantedRepo> {
    let solution = run.to_approve(run.solution_version);
    let solution = solution.map(|s| s.repos.as_slice()).unwrap_or_default();
    let steps = run.scheme.steps.iter();
    let steps = steps.flat_map(|s| run.asked_for_repos(&s.id).unwrap_or_default());
    let mut all: Vec<WantedRepo> = Vec::new();
    for repo in solution.iter().chain(steps) {
        if !all.iter().any(|r| r.name == repo.name) {
            all.push(repo.clone());
        }
    }
    places::missing(&all, &run.places)
}

/// `cards` runs git, so it is called only when the user is asked about
/// repositories.
fn view(
    run: Option<Run>,
    error: Option<String>,
    can_start: Option<String>,
    cards: impl FnOnce(&[WantedRepo]) -> Vec<PlaceCard>,
) -> PipelineView {
    let mut view = PipelineView {
        run: None,
        now: None,
        solution_html: None,
        offered_html: None,
        carried: None,
        hold: None,
        research: None,
        stand: BTreeMap::new(),
        other_kind: false,
        text_html: BTreeMap::new(),
        cards: Vec::new(),
        moved: Vec::new(),
        hand_over: can_start.is_none().then_some(HandOverBy::Rule),
        error,
        can_start,
    };
    let Some(run) = run else {
        return view;
    };
    view.hand_over = hand_over_by(&run);
    view.hold = run.hold();
    view.other_kind = run.is_other_kind();
    view.research = run.research().map(|r| ResearchView {
        points: r.points.clone(),
        text_html: to_shown_html(&r.text),
        summary_html: to_shown_html(&r.summary),
        summary_wiki: to_wiki(&r.summary),
    });
    if let (Some(old), Some(new)) = (&run.approved, &run.offered) {
        view.carried = Some(factory::carried(old, &run.choices, new));
    }
    let solution = run.approved.as_ref().or(run.proposed());
    view.solution_html = solution.map(|s| to_full_html(&s.text));
    view.offered_html = run.offered.as_ref().map(|s| to_full_html(&s.text));
    for (id, step) in &run.steps {
        let stand = match &step.result {
            Some(StepResult::Text { text }) => {
                view.text_html.insert(id.clone(), to_full_html(text));
                continue;
            }
            Some(StepResult::StandPlan(plan)) => plan.markdown(),
            Some(StepResult::StandCheck(check)) => check.markdown(),
            _ => continue,
        };
        if !stand.is_empty() {
            let (html, wiki) = (to_shown_html(&stand), to_wiki(&stand));
            view.stand.insert(id.clone(), StandView { html, wiki });
        }
    }
    let asked = asked(&run);
    if !asked.is_empty() {
        view.cards = cards(&asked);
    }
    view.now = Some(now(&run));
    view.run = Some(run);
    view
}

const DONE: &str = "The task is done in Jira";

/// Why the task's pipeline cannot be started, or started over.
fn why_not(st: &AppState, agents: &AgentStore, scheme: &Path, key: &str) -> Option<String> {
    if let Some(why) = st.pipelines.refused() {
        return Some(why);
    }
    let run = st.pipelines.run(key);
    if run.as_ref().is_some_and(|run| run.approved.is_some()) {
        return Some(APPROVED.into());
    }
    let board = lock(&st.board);
    let issue = board.iter().find(|i| i.key == key);
    let issue = issue.or(run.as_ref().map(|r| &r.issue));
    if issue.is_some_and(Issue::is_done) {
        return Some(DONE.into());
    }
    let kind = issue.map(|i| i.kind).unwrap_or_default();
    drop(board);
    if last_analysis(st.analysis.store(), key).is_none() {
        return Some(NOT_ANALYSED.into());
    }
    plan(agents, scheme, kind).err()
}

fn repo_root(st: &AppState) -> Option<PathBuf> {
    lock(&st.config).root()
}

/// What the tab shows; a ready pipeline counts as looked at from here on.
pub(super) fn look(
    st: &AppState,
    agents: &AgentStore,
    scheme: &Path,
    key: &str,
) -> Result<PipelineView, CmdError> {
    safe_component(key)?;
    let run = st.pipelines.run(key);
    if run.as_ref().is_some_and(|run| run.is_ready() && !run.seen) {
        st.pipelines.seen(key);
    }
    let error = st.pipelines.error(key);
    let can_start = why_not(st, agents, scheme, key);
    let moved = run.as_ref().map(runner::moved).unwrap_or_default();
    let view = view(run, error, can_start, |asked| {
        places::cards(asked, repo_root(st).as_deref(), key, &st.worktrees.path)
    });
    Ok(PipelineView { moved, ..view })
}

/// The last analysis that was finished, and when. By its file, which only a
/// run that succeeds replaces: the state forgets the time as soon as the
/// analysis is made again.
fn last_analysis(store: &Store, key: &str) -> Option<(i64, PathBuf)> {
    let path = store.result_path(key);
    let meta = path.metadata().ok().filter(|m| m.is_file())?;
    let at = chrono::DateTime::<chrono::Utc>::from(meta.modified().ok()?);
    Some((at.timestamp(), path))
}

/// The scheme for tasks of `kind`, that of the file `scheme` but for analytics, with the agents its steps use, if it can be
/// run; else why not, with the scheme if the file can be read as one.
fn read_plan(
    agents: &AgentStore,
    scheme: &Path,
    kind: TaskKind,
) -> Result<(Scheme, Vec<Agent>), (Option<Scheme>, SchemeError)> {
    let scheme = match kind.ends_in_research() {
        true => Scheme::analytics(),
        false => Scheme::load(scheme).map_err(|message| {
            let step = None;
            (None, SchemeError { step, message })
        })?,
    };
    let mut used: Vec<Agent> = Vec::new();
    let mut error = None;
    for step in &scheme.steps {
        let PipeKind::Agent { agent: id, .. } = &step.kind else {
            continue;
        };
        if used.iter().any(|a| a.id == *id) {
            continue;
        }
        match agents.get(id) {
            Ok(agent) => used.push(agent),
            Err(message) => {
                let step = Some(step.id.clone());
                error.get_or_insert(SchemeError { step, message });
            }
        }
    }
    match error.or_else(|| scheme.check(&used).err()) {
        None => Ok((scheme, used)),
        Some(error) => Err((Some(scheme), error)),
    }
}

fn plan(
    agents: &AgentStore,
    scheme: &Path,
    kind: TaskKind,
) -> Result<(Scheme, Vec<Agent>), String> {
    read_plan(agents, scheme, kind).map_err(|(_, SchemeError { step, message })| match step {
        Some(step) => format!("The factory's step `{step}`: {message}"),
        None => format!("The factory cannot be run: {message}"),
    })
}

/// The worktrees of a solution jirmux accepts by itself.
fn make_by_rule(st: &AppState, key: &str, wanted: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
    let not_made = |message| Hold::Worktree {
        repo: None,
        message,
    };
    let analysis = st.analysis.state(key).map_err(not_made)?;
    if analysis
        .as_ref()
        .is_some_and(|a| a.outdated || a.is_active())
    {
        // The solution is of an older text, though no new analysis tells it yet.
        return Err(Hold::TaskChanged);
    }
    let picked = analysis.into_iter().flat_map(|a| a.repos);
    let picked: Vec<_> = picked.map(|r| r.name).collect();
    let (root, trees) = (repo_root(st), &st.worktrees.path);
    let cards = places::cards(wanted, root.as_deref(), key, trees);
    let choices = places::by_rule(&cards, &picked)?;
    places::make(wanted, &choices, root.as_deref(), key, trees).map_err(|e| not_made(e.message))
}

/// What the chat of a step is started with. `agent` has the access of the step.
fn agent_chat(
    issue: &Issue,
    step: &PipeStep,
    agent: &Agent,
    skills: &[Skill],
) -> Result<AgentChat, String> {
    let PipeKind::Agent { result, .. } = &step.kind else {
        return Err(format!("The step `{}` has no agent", step.id));
    };
    Ok(AgentChat {
        key: issue.key.clone(),
        title: step.name.clone(),
        access: agent.access,
        note: prompts::note(agent, skills, *result),
        all_repos: *result == ResultKind::Research,
        commands: agent.commands.clone(),
        mcp: agent.mcp.clone(),
    })
}

fn new_agent(agents: &AgentStore, name: &str) -> Result<Agent, String> {
    let name = name.trim();
    let agent = Agent {
        id: agents.new_id(name),
        name: name.into(),
        // One that is empty cannot be saved.
        prompt: "Do the task of the step.".into(),
        model: ModelChoice::default(),
        access: Access::Read,
        skills: Vec::new(),
        commands: Vec::new(),
        mcp: Vec::new(),
    };
    agents.save(&agent)?;
    Ok(agent)
}

/// Refuses an agent the scheme uses, and any while that cannot be told.
fn delete_unused(agents: &AgentStore, scheme: &Path, id: &str) -> Result<(), String> {
    let scheme = Scheme::load(scheme)
        .map_err(|e| format!("Cannot tell whether the factory uses this agent: {e}"))?;
    let uses = |s: &&PipeStep| matches!(&s.kind, PipeKind::Agent { agent, .. } if agent == id);
    if let Some(step) = scheme.steps.iter().find(uses) {
        return Err(format!(
            "The factory's step `{}` uses this agent",
            step.name
        ));
    }
    agents.delete(id)
}

/// Saves `agent` over the one it was made from. Refuses (`agent_changed`) when
/// the file holds something else by now, or cannot be read: the user changes
/// it by hand too.
fn save_over(agents: &AgentStore, agent: &Agent, was: &Agent) -> Result<(), CmdError> {
    if agents.get(&agent.id).as_ref() != Ok(was) {
        return Err(CmdError::agent_changed());
    }
    Ok(agents.save(agent)?)
}

fn agent_store() -> AgentStore {
    AgentStore::new(config::home_dir().join(".jirmux/agents"))
}

/// Between comparing an agent's file and writing it nothing else may change it.
fn change_agents<T>(f: impl FnOnce(&AgentStore) -> Result<T, CmdError>) -> Result<T, CmdError> {
    static CHANGING: Mutex<()> = Mutex::new(());
    let _guard = lock(&CHANGING);
    f(&agent_store())
}

fn scheme_path() -> PathBuf {
    config::home_dir().join(".jirmux/pipeline.toml")
}

/// The skills of this machine, if the agent names any.
fn skills_for(agent: &Agent) -> Vec<Skill> {
    match agent.skills.is_empty() {
        true => Vec::new(),
        false => agents::skills(&config::home_dir()),
    }
}

// ---- the app as the worker sees it ----

pub(super) struct AppWorld {
    /// None in the live test.
    pub app: Option<AppHandle>,
    pub state: Arc<AppState>,
    pub chats: Arc<Manager>,
    pub agents: AgentStore,
    /// The file of the scheme.
    pub scheme: PathBuf,
}

/// Loads the pipelines and sets them to work.
pub fn startup(app: &AppHandle, state: &Arc<AppState>, chats: &Chats) {
    let world = Arc::new(AppWorld {
        app: Some(app.clone()),
        state: state.clone(),
        chats: chats.manager.clone(),
        agents: agent_store(),
        scheme: scheme_path(),
    });
    // Beside the folder of the runs: each of those is a task.
    let file = config::home_dir().join(".jirmux/pipeline.lock");
    load_alone(&state.pipelines, world, &file, LOCK_WAIT);
}

/// `load`, unless another jirmux has the pipelines.
fn load_alone(pipelines: &Arc<Pipelines>, world: Arc<dyn World>, file: &Path, wait: Duration) {
    match lock_alone(file, wait) {
        Ok(alone) => {
            pipelines.hold(alone);
            load(pipelines, world);
        }
        Err(why) => pipelines.refuse(why, world),
    }
}

pub(super) fn load(pipelines: &Arc<Pipelines>, world: Arc<dyn World>) {
    pipelines.startup(world.clone());
    for run in pipelines.all() {
        // One that ended while jirmux quit was told to nobody.
        let key = &run.issue.key;
        if let Some((at, _)) = world.analysis(key).filter(|(at, _)| *at > run.analysis_at) {
            pipelines.post(key, Event::AnalysisRedone { at });
        }
    }
    // The UI may have asked before they were there.
    for key in pipelines.keys() {
        world.changed(&key);
    }
}

impl World for AppWorld {
    fn config(&self) -> PipelineConfig {
        lock(&self.state.config).pipeline.clone()
    }

    fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
        plan(&self.agents, &self.scheme, kind)
    }

    fn analysis(&self, key: &str) -> Option<(i64, PathBuf)> {
        last_analysis(self.state.analysis.store(), key)
    }

    fn start_chat(&self, issue: &Issue, step: &PipeStep, agent: &Agent) -> Result<String, String> {
        let chat = agent_chat(issue, step, agent, &skills_for(agent))?;
        let id = self.chats.create_agent(chat, agent.model.clone());
        id.map_err(|e| e.message)
    }

    fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError> {
        // The user may have it open in a terminal: two would write to it. A new
        // one cannot be, and asking takes a while.
        if self.chats.has_transcript(chat) {
            let free = check_start(&self.chats, chat, false);
            free.map_err(|e| ChatError::new(&e.code, e.message))?;
        }
        self.chats.send_to_agent(chat, issue, text)
    }

    fn stop_chat(&self, chat: &str) -> u64 {
        // One that is gone does not work either.
        self.chats.stop(chat).unwrap_or(0)
    }

    fn unheard(&self, chat: &str, failed: bool) {
        self.chats.unheard(chat, failed);
    }

    fn quiet_for(&self, chat: &str) -> Option<Quiet> {
        self.chats.quiet_for(chat)
    }

    fn make_places(&self, key: &str, wanted: &[WantedRepo]) -> Result<Vec<Place>, Hold> {
        make_by_rule(&self.state, key, wanted)
    }

    fn review(
        &self,
        key: &str,
        job: &Job,
        cancel: &Cancel,
        on_stage: &dyn Fn(&str),
    ) -> Result<Report, Failure> {
        let dir = self.state.pipelines.dir(key);
        let reviewer = Reviewer {
            revmux: revmux::find().ok_or(Failure::Missing)?,
            claude: find_claude().ok_or_else(|| Failure::Other(CLAUDE_NOT_FOUND.into()))?,
            env: lock(&self.state.config).agent_env.clone(),
            dir: dir
                .map_err(|e| Failure::Other(e.to_string()))?
                .join("revmux"),
            timeout: revmux::TIMEOUT,
        };
        reviewer.run(job, cancel, on_stage)
    }

    fn command(&self, key: &str, task: &Task, cancel: &Cancel) -> Result<CommandRun, Broken> {
        let dir = self.state.pipelines.dir(key);
        let dir = dir.map_err(|e| Broken::Other(e.to_string()))?;
        let env = lock(&self.state.config).agent_env.clone();
        let dir = dir.join("commands");
        command_step::run(task, &env, &dir, command_step::TIMEOUT, cancel)
    }

    fn changed(&self, key: &str) {
        if let Some(app) = &self.app {
            let _ = app.emit("pipeline-changed", key);
        }
    }

    fn notify(&self, issue: &Issue, news: News, step: &str) {
        let run = self.state.pipelines.run(&issue.key);
        let chat = run.as_ref().and_then(|run| chat_of(run, step));
        if chat.is_some_and(|chat| self.chats.is_watched(chat)) {
            // The user sees it happen, as with a chat of their own.
            return;
        }
        let label = run.map_or("", |run| news_label(&run, step));
        notify::show_pipeline(issue, news, label);
    }

    fn now(&self) -> i64 {
        chrono::Utc::now().timestamp()
    }
}

// ---- Tauri commands ----

/// Waits until the worker has applied the event.
async fn ask(state: Shared<'_>, key: String, event: Event) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(st.pipelines.ask(&key, event)?)).await
}

#[tauri::command]
pub async fn get_pipeline(state: Shared<'_>, key: String) -> Result<PipelineView, CmdError> {
    let st = state.inner().clone();
    blocking(move || look(&st, &agent_store(), &scheme_path(), &key)).await
}

/// Those of all tasks, the most urgent first.
#[tauri::command]
pub async fn pipelines(state: Shared<'_>) -> Result<Vec<PipelineSummary>, CmdError> {
    let st = state.inner().clone();
    blocking(move || match st.pipelines.refused() {
        Some(why) => Err(why.into()),
        None => Ok(summaries(&st.pipelines.all())),
    })
    .await
}

/// What waits for the user in all tasks. Where another jirmux has the pipelines,
/// only the chats.
#[tauri::command]
pub async fn inbox(state: Shared<'_>, chats: SharedChats<'_>) -> Result<Inbox, CmdError> {
    let (st, manager) = (state.inner().clone(), chats.manager.clone());
    blocking(move || Ok(inbox::inbox(&st.pipelines.all(), &manager.active()))).await
}

/// Only behind the user's click, which stands for the approval of a solution
/// that leaves nothing to decide. `replace_broken`: from the tab, which tells of
/// a run there that cannot be read.
#[tauri::command]
pub async fn hand_over(
    state: Shared<'_>,
    issue: Issue,
    replace_broken: bool,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        if issue.is_done() {
            return Err(DONE.to_string().into());
        }
        Ok(st.pipelines.hand_over(&issue, replace_broken)?)
    })
    .await
}

/// Another option of a decision of the approved solution.
#[tauri::command]
pub async fn change_decision(
    state: Shared<'_>,
    key: String,
    version: u32,
    decision: u32,
    option: u32,
) -> Result<(), CmdError> {
    let event = Event::ChangeDecision {
        version,
        decision,
        option,
    };
    ask(state, key, event).await
}

/// Out of the Inbox; the pipeline stays as it is.
#[tauri::command]
pub async fn file_ready(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    ask(state, key, Event::File).await
}

/// Anew, while no solution is approved.
#[tauri::command]
pub async fn start_over(state: Shared<'_>, issue: Issue) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        if issue.is_done() {
            return Err(DONE.to_string().into());
        }
        Ok(st.pipelines.start_over(&issue)?)
    })
    .await
}

/// Only behind the user's click, with what stood on the card: makes the
/// worktrees and lets the code be written. The first solution or an offered one.
#[tauri::command]
pub async fn approve_solution(
    state: Shared<'_>,
    key: String,
    version: u32,
    choices: Vec<PlaceChoice>,
    picks: Vec<Pick>,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let root = repo_root(&st);
        let trees = &st.worktrees.path;
        st.pipelines
            .approve(&key, version, &choices, &picks, root.as_deref(), trees)
    })
    .await
}

#[tauri::command]
pub async fn send_back_solution(
    state: Shared<'_>,
    key: String,
    comment: String,
) -> Result<(), CmdError> {
    ask(state, key, Event::SentBack { comment }).await
}

/// Only behind the user's click, with the research of `version` on the screen.
#[tauri::command]
pub async fn accept_research(state: Shared<'_>, key: String, version: u32) -> Result<(), CmdError> {
    ask(state, key, Event::ResearchAccepted { version }).await
}

/// The approved solution stays.
#[tauri::command]
pub async fn drop_offer(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    ask(state, key, Event::OfferDropped).await
}

/// As `approve_solution`, for the repositories a step asks for.
#[tauri::command]
pub async fn add_pipeline_repos(
    state: Shared<'_>,
    key: String,
    step: String,
    choices: Vec<PlaceChoice>,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let root = repo_root(&st);
        let trees = &st.worktrees.path;
        st.pipelines
            .add_repos(&key, &step, &choices, root.as_deref(), trees)
    })
    .await
}

#[tauri::command]
pub async fn refuse_pipeline_repos(
    state: Shared<'_>,
    key: String,
    step: String,
    comment: String,
) -> Result<(), CmdError> {
    ask(state, key, Event::ReposRefused { step, comment }).await
}

/// Nothing new starts; what works ends its turn.
#[tauri::command]
pub async fn pause_pipeline(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    ask(state, key, Event::Pause).await
}

#[tauri::command]
pub async fn continue_pipeline(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    ask(state, key, Event::Continue).await
}

/// Interrupts the chats.
#[tauri::command]
pub async fn stop_pipeline(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    ask(state, key, Event::Stop).await
}

/// Stops the agents and sets the run aside for good.
#[tauri::command]
pub async fn close_pipeline(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || st.pipelines.close(&key)).await
}

#[tauri::command]
pub async fn retry_step(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::Retry { step }).await
}

/// What the checks have found, to the one who writes the code.
#[tauri::command]
pub async fn send_findings(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::SendFindings { step }).await
}

/// The code that changes stored data may go on to the checks.
#[tauri::command]
pub async fn go_on_with_data(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::StoredDataSeen { step }).await
}

/// The code goes on without a check that could not be made, or a plan for the stand.
#[tauri::command]
pub async fn skip_review(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::SkipCheck { step }).await
}

/// The findings go back by themselves again, or the code is reviewed though the
/// tokens are used up.
#[tauri::command]
pub async fn loop_on(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let tokens = lock(&state.config).pipeline.tokens_for_reviews();
    ask(state, key, Event::LoopOn { tokens }).await
}

/// The commits that came after a ready run was checked are checked too.
#[tauri::command]
pub async fn check_again(state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(st.pipelines.check_again(&key)?)).await
}

/// Whether the reviews can run: revmux is installed.
#[tauri::command]
pub async fn revmux_found() -> Result<bool, CmdError> {
    blocking(|| Ok(revmux::find().is_some())).await
}

/// The disputed findings in `fix` have to be fixed after all, by number; with the
/// Implementer's reasons for the others the user agrees.
#[tauri::command]
pub async fn settle_disputes(
    state: Shared<'_>,
    key: String,
    fix: Vec<u32>,
) -> Result<(), CmdError> {
    ask(state, key, Event::Disputes { fix }).await
}

/// It is taken as it is.
#[tauri::command]
pub async fn accept_findings(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::AcceptFindings { step }).await
}

#[tauri::command]
pub async fn list_agents() -> Result<Vec<AgentEntry>, CmdError> {
    blocking(|| Ok(agent_store().list()?)).await
}

/// `was`: the agent the user changed, as `list_agents` told it.
#[tauri::command]
pub async fn save_agent(agent: Agent, was: Agent) -> Result<(), CmdError> {
    blocking(move || change_agents(|agents| save_over(agents, &agent, &was))).await
}

#[tauri::command]
pub async fn create_agent(name: String) -> Result<Agent, CmdError> {
    blocking(move || change_agents(|agents| Ok(new_agent(agents, &name)?))).await
}

/// A built-in one, back to what it was.
#[tauri::command]
pub async fn reset_agent(id: String) -> Result<(), CmdError> {
    blocking(move || change_agents(|agents| Ok(agents.reset(&id)?))).await
}

#[tauri::command]
pub async fn delete_agent(id: String) -> Result<(), CmdError> {
    blocking(move || change_agents(|agents| Ok(delete_unused(agents, &scheme_path(), &id)?))).await
}

#[tauri::command]
pub async fn list_skills() -> Result<Vec<Skill>, CmdError> {
    blocking(|| Ok(agents::skills(&config::home_dir()))).await
}

/// What jirmux adds to the agent's prompt in any step.
#[tauri::command]
pub async fn agent_fixed_text(agent: Agent) -> Result<String, CmdError> {
    blocking(move || Ok(prompts::added(&agent, &skills_for(&agent), None))).await
}

#[tauri::command]
pub async fn set_pipeline_settings(
    state: Shared<'_>,
    settings: PipelineConfig,
) -> Result<(), CmdError> {
    update_shared(state.inner().clone(), move |c| {
        c.pipeline = PipelineConfig {
            tasks: settings.tasks.clamp(1, MOST_AT_ONCE),
            architects: settings.architects.clamp(1, MOST_AT_ONCE),
            reviews: settings.reviews.clamp(1, MOST_AT_ONCE),
            review_tokens: settings.review_tokens.clamp(1, 999),
            ..settings
        };
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn pipeline_scheme(kind: TaskKind) -> Result<PipelineScheme, CmdError> {
    blocking(move || {
        let (scheme, error) = match read_plan(&agent_store(), &scheme_path(), kind) {
            Ok((scheme, _)) => (Some(scheme), None),
            Err((scheme, error)) => (scheme, Some(error)),
        };
        Ok(PipelineScheme { scheme, error })
    })
    .await
}

#[cfg(test)]
pub(crate) mod tests;
