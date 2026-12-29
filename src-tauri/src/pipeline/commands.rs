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
    /// What the review does now: the repository, and the stage as revmux names it.
    pub stage: Option<(String, String)>,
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
        // The other check is still to come.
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
            can_settle: run.is_review(id) && run.can_settle(),
            can_loop: run.can_loop_on(id),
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
        agent: inbox::agent_name(run, &now.step.id).map(String::from),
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
        if let Some(StepResult::Text { text }) = &step.result {
            view.text_html.insert(id.clone(), to_full_html(text));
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

/// The code goes on without a review that cannot be made.
#[tauri::command]
pub async fn skip_review(state: Shared<'_>, key: String, step: String) -> Result<(), CmdError> {
    ask(state, key, Event::SkipReview { step }).await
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
pub(crate) mod tests {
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
    const CODE: &str =
        "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";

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
        fn review(
            &self,
            _: &str,
            _: &Job,
            _: &Cancel,
            _: &dyn Fn(&str),
        ) -> Result<Report, Failure> {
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
}
