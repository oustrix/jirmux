//! What waits for the user in all tasks: one row for each. Pure.

use serde::Serialize;
use ts_rs::TS;

use super::commands::{NEW_SOLUTION, Now, Standing, now, word_of};
use super::engine::{PipeState, Run, WaitsFor, Why};
use super::factory::Hold;
use super::fixing::{LoopHold, ROUNDS};
use super::result::Solution;
use super::runner::priority_rank;
use crate::chat::manager::{ActiveChat, Ask, ChatState};
use crate::jira::Issue;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Inbox {
    /// What holds work first, then what is ready.
    pub rows: Vec<InboxRow>,
    /// The pipelines at work, and those that wait for a place.
    pub working: u32,
    pub queued: u32,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct InboxRow {
    pub issue: Issue,
    pub kind: InboxKind,
    /// The most urgent thing, in a few words.
    pub label: String,
    /// What else waits in the task, in the same words.
    pub also: Vec<String>,
    /// The id of the step it is about.
    pub step: Option<String>,
    /// The chat that has to be answered.
    pub chat: Option<String>,
    /// It is a chat that has failed: a look at it is enough for the row to go.
    pub failed: bool,
    /// Since when it waits, where that is known.
    #[ts(type = "number | null")]
    pub since: Option<i64>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InboxKind {
    /// A step of the pipeline.
    Pipeline,
    /// A chat, of the user or of an agent.
    Chat,
    /// The pipeline has ended.
    Ready,
}

const LEFT_BOARD: &str = "paused: the task left the board";
const READY: &str = "ready for a pull request";
const RESEARCHED: &str = "analytics is ready";

/// Everything that waits for the user; `chats` with the most urgent first.
pub fn inbox(runs: &[Run], chats: &[ActiveChat]) -> Inbox {
    let mut all: Vec<InboxRow> = runs.iter().flat_map(of_run).collect();
    all.extend(chats.iter().filter_map(|chat| of_chat(runs, chat)));
    let mut rows: Vec<InboxRow> = Vec::new();
    // Stable: a pipeline comes before the chats of its task, and what holds work
    // before what is ready.
    all.sort_by_key(|row| row.kind == InboxKind::Ready);
    for row in all {
        match rows.iter_mut().find(|r| r.issue.key == row.issue.key) {
            Some(first) => first.also.push(row.label),
            None => rows.push(row),
        }
    }
    rows.sort_by_cached_key(|row| {
        (
            row.kind == InboxKind::Ready,
            priority_rank(row.issue.priority.as_deref()),
            row.since.unwrap_or(i64::MAX),
            row.issue.key.clone(),
        )
    });
    let working = runs.iter().filter(|run| works(run)).count();
    let queued = runs.iter().filter(|run| !works(run) && is_queued(run));
    Inbox {
        rows,
        working: working as u32,
        queued: queued.count() as u32,
    }
}

/// At work, or being looked at by jirmux itself.
fn works(run: &Run) -> bool {
    let mut steps = run.scheme.steps.iter();
    let found = run.steps.values().any(|s| s.state == PipeState::Found);
    run.is_at_work()
        || found && !run.paused
        || steps.any(|s| run.waits_for(&s.id) == Some(WaitsFor::Rule))
}

fn is_queued(run: &Run) -> bool {
    run.startable().iter().any(|id| !run.held_as_done(id))
}

/// What the user has to do in the pipeline, the first of it; `None` when it does
/// not wait for them. Said also of one that is not handed over: its card shows it.
pub(super) fn asks(run: &Run, now: &Now) -> Option<String> {
    match now.standing {
        Standing::NeedsYou => Some(label(run, &now.step)),
        Standing::Ready => None,
        _ if run.left_board && !run.issue.is_done() => Some(LEFT_BOARD.into()),
        _ => None,
    }
}

fn of_run(run: &Run) -> Vec<InboxRow> {
    if !run.counts_for_user() {
        return Vec::new();
    }
    let now = now(run);
    let row = |kind, step: &str, label| {
        let s = run.steps.get(step);
        let offers = is_offer(run, step);
        let since = s.and_then(|s| s.since.or(s.finished_at).or(s.started_at));
        let question = s.filter(|s| !offers && s.why == Some(Why::Question));
        InboxRow {
            issue: run.issue.clone(),
            kind,
            label,
            also: Vec::new(),
            step: Some(step.into()),
            chat: question.and_then(|s| s.chat.clone()),
            failed: false,
            since: if offers { Some(run.offered_at) } else { since },
        }
    };
    if let Some(first) = asks(run, &now) {
        let mut rows = vec![row(InboxKind::Pipeline, &now.step, first)];
        if now.standing == Standing::NeedsYou {
            let steps = run.scheme.steps.iter().map(|s| s.id.as_str());
            let others = steps.filter(|id| *id != now.step && now.steps[*id].needs_you);
            rows.extend(others.map(|id| row(InboxKind::Pipeline, id, label(run, id))));
            if run.offered.is_some() && !is_offer(run, &now.step) {
                let step = run.solution_step().map_or("", |(step, _)| &step.id);
                rows.push(row(InboxKind::Pipeline, step, NEW_SOLUTION.into()));
            }
        }
        return rows;
    }
    if now.standing == Standing::Ready && run.filed != Some(true) && !run.issue.is_done() {
        let ready = match run.research_step() {
            Some(_) => RESEARCHED,
            None => READY,
        };
        return vec![row(InboxKind::Ready, &now.step, ready.into())];
    }
    Vec::new()
}

/// The step calls the user only for the solution that is offered.
fn is_offer(run: &Run, step: &str) -> bool {
    let proposes = run.solution_step().is_some_and(|(s, _)| s.id == step);
    let calls = run.steps.get(step).is_some_and(|s| s.why.is_some());
    run.offered.is_some() && proposes && !calls
}

/// The step's agent, with its part of the task: several of them may ask at once.
pub(super) fn who(run: &Run, step: &str) -> Option<String> {
    let agent = agent_name(run, step)?;
    let part = run.scheme.step(step).filter(|s| s.is_part());
    Some(match part {
        Some(part) => format!("{agent} ({})", part.name),
        None => agent.into(),
    })
}

fn label(run: &Run, step: &str) -> String {
    let agent = || {
        let name = || run.scheme.step(step).map_or("The step", |s| &s.name);
        who(run, step).unwrap_or_else(|| name().into())
    };
    match run.steps.get(step).and_then(|s| s.why.as_ref()) {
        Some(Why::Approval) => approval_label(run),
        Some(Why::Question) => format!("{} asks", agent()),
        Some(Why::Failed { .. } | Why::NoBlock | Why::ChatDeleted) => {
            format!("{} failed", agent())
        }
        Some(Why::Loop {
            hold: LoopHold::Rounds,
        }) => {
            let left = count(run.left().0, "finding");
            format!("{ROUNDS} rounds, {left} left")
        }
        Some(Why::Findings | Why::Stand) if run.can_settle() => count(run.left().1, "dispute"),
        None if run.offered.is_some() => NEW_SOLUTION.into(),
        why => word_of(run, why).into(),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn agent_name<'a>(run: &'a Run, step: &str) -> Option<&'a str> {
    let agent = run.scheme.agent_of(step, &run.agents)?;
    Some(&agent.name)
}

/// Why the rule did not hold; without one, the user approves.
fn approval_label(run: &Run) -> String {
    // Why it would be the user's does not matter: it cannot be approved.
    match run.hold().filter(|_| !run.is_other_kind()) {
        Some(Hold::Decisions) => match run.proposed().map_or(0, Solution::yours) {
            1 => "1 decision is yours".into(),
            n => format!("{n} decisions are yours"),
        },
        Some(Hold::Questions) => "open questions".into(),
        Some(Hold::StoredData { .. }) => "stored data changes".into(),
        Some(Hold::NotListed) => "its decisions are not listed".into(),
        Some(Hold::TaskChanged) => "the task has changed or was analysed again".into(),
        Some(Hold::Discussed) => "the Architect's chat went on after the solution".into(),
        Some(Hold::Repos { .. }) => "a repository the analysis did not pick".into(),
        Some(Hold::Worktree { repo, .. }) => match repo {
            Some(repo) => format!("worktree: {repo}"),
            None => "its worktrees are not made".into(),
        },
        None => word_of(run, Some(&Why::Approval)).into(),
    }
}

fn of_chat(runs: &[Run], chat: &ActiveChat) -> Option<InboxRow> {
    let of_agent = runs
        .iter()
        .find_map(|run| Some((run, run.chat_step(&chat.id)?)));
    let failed = chat.state == ChatState::Failed;
    if let Some((run, step)) = of_agent {
        // How a step that is not done goes on after a failure is told by its
        // pipeline.
        let told = failed
            && run
                .steps
                .get(step)
                .is_none_or(|s| s.state != PipeState::Done);
        if !run.counts_for_user() || told {
            return None;
        }
    }
    let does = match (chat.state, chat.asks) {
        (ChatState::Failed, _) => "failed",
        (ChatState::NeedsYou, Some(Ask::Permission)) => "asks for permission",
        (ChatState::NeedsYou, Some(Ask::Plan)) => "has a plan to approve",
        (ChatState::NeedsYou, _) => "asks",
        _ => return None,
    };
    let who = of_agent.and_then(|(run, step)| who(run, step));
    Some(InboxRow {
        issue: of_agent.map_or(&chat.issue, |(run, _)| &run.issue).clone(),
        kind: InboxKind::Chat,
        label: format!("{} {does}", who.as_deref().unwrap_or("a chat")),
        also: Vec::new(),
        step: of_agent.map(|(_, step)| step.into()),
        chat: Some(chat.id.clone()),
        failed,
        since: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::manager::Ask;
    use crate::pipeline::commands::tests::{issue, researched, run_at, solution};
    use crate::pipeline::engine::Event;
    use crate::pipeline::engine::PipeState::{self, Done, Interrupted, NeedsYou, Waiting, Working};
    use crate::pipeline::factory::HandOver;
    use crate::pipeline::result::{Decision, StepResult};
    use crate::pipeline::scheme::Scheme;

    fn handed(step: &str, state: PipeState, why: Option<Why>) -> Run {
        let mut run = run_at(step, state, why);
        run.factory = Some(HandOver {
            at: 1,
            analysis_at: 1,
            hold: None,
            fixes: true,
        });
        run
    }

    fn of(key: &str, run: Run) -> Run {
        let issue = issue(key);
        Run { issue, ..run }
    }

    fn done(mut run: Run) -> Run {
        run.issue.status_category = "done".into();
        run
    }

    fn ready() -> Run {
        let mut run = handed("ready", Done, None);
        run.approved = Some(solution("One", &["api"]));
        run
    }

    fn chat(key: &str, id: &str, state: ChatState, agent: bool) -> ActiveChat {
        ActiveChat {
            id: id.into(),
            title: Some("Title".into()),
            issue: issue(key),
            state,
            asks: (state == ChatState::NeedsYou).then_some(Ask::Permission),
            agent,
        }
    }

    #[test]
    fn a_research_waits_and_is_ready_in_its_own_words() {
        let mut run = researched();
        // Only prepared.
        assert_eq!(inbox(&[run.clone()], &[]).rows, []);
        run.apply(Event::HandOver, 20).unwrap();
        let rows = inbox(&[run.clone()], &[]).rows;
        assert_eq!(rows[0].label, "research to discuss");
        assert_eq!(rows[0].step.as_deref(), Some("approval"));
        let version = run.solution_version;
        run.apply(Event::ResearchAccepted { version }, 30).unwrap();
        let rows = inbox(&[run], &[]).rows;
        assert_eq!(
            (rows[0].kind, &*rows[0].label),
            (InboxKind::Ready, "analytics is ready")
        );
    }

    fn keys(inbox: &Inbox) -> Vec<&str> {
        inbox.rows.iter().map(|r| r.issue.key.as_str()).collect()
    }

    fn whys() -> Vec<Option<Why>> {
        vec![
            None,
            Some(Why::Approval),
            Some(Why::Question),
            Some(Why::NoBlock),
            Some(Why::Failed {
                message: "x".into(),
            }),
            Some(Why::Stopped),
            Some(Why::ChatDeleted),
            Some(Why::Repos { repos: Vec::new() }),
            Some(Why::Tests),
            Some(Why::Findings),
            Some(Why::Command),
            Some(Why::NoRevmux),
            Some(Why::Loop {
                hold: LoopHold::Rounds,
            }),
            Some(Why::StoredData { files: Vec::new() }),
            Some(Why::Restarted),
            Some(Why::Limit { until: 5, of: None }),
        ]
    }

    #[test]
    fn nothing_waits_without_a_row() {
        for step in ["solution", "approval", "code", "ready"] {
            for state in [Waiting, Working, NeedsYou, Interrupted, Done] {
                for why in whys() {
                    for (paused, left_board) in [(false, false), (true, false), (true, true)] {
                        let mut run = handed(step, state, why.clone());
                        (run.paused, run.left_board) = (paused, left_board);
                        let standing = now(&run).standing;
                        let waits = matches!(standing, Standing::NeedsYou | Standing::Ready);
                        let rows = inbox(std::slice::from_ref(&run), &[]).rows;
                        assert_eq!(
                            rows.len(),
                            usize::from(waits || left_board),
                            "{step} {state:?} {why:?} {paused} {left_board}"
                        );
                        if let Some(row) = rows.first() {
                            assert!(!row.label.is_empty() && row.step.is_some());
                            assert_eq!(row.kind == InboxKind::Ready, standing == Standing::Ready);
                        }
                    }
                }
            }
        }
        // An offer beside work that goes on.
        let mut run = handed("code", Working, None);
        run.approved = Some(solution("One", &[]));
        run.offered = Some(solution("Two", &[]));
        let rows = inbox(&[run], &[]).rows;
        assert_eq!(rows[0].label, "new solution");
        assert_eq!(rows[0].step.as_deref(), Some("solution"));
    }

    #[test]
    fn labels_say_what_it_is_about() {
        let label = |run: Run| inbox(&[run], &[]).rows.remove(0).label;
        for (step, why, expected) in [
            ("solution", Why::Question, "Architect asks"),
            ("code", Why::NoBlock, "Implementer failed"),
            ("code", Why::ChatDeleted, "Implementer failed"),
            ("code", Why::Restarted, "interrupted"),
            ("code", Why::Tests, "tests to look at"),
            (
                "code",
                Why::StoredData { files: vec![] },
                "the code changes stored data",
            ),
            ("code", Why::Repos { repos: vec![] }, "another repository"),
        ] {
            assert_eq!(label(handed(step, NeedsYou, Some(why))), expected);
        }
        let mut run = handed("code", Waiting, None);
        (run.paused, run.left_board) = (true, true);
        assert_eq!(label(run), "paused: the task left the board");
        assert_eq!(label(ready()), "ready for a pull request");

        let decision = |reversible| Decision {
            id: 1,
            question: "q".into(),
            options: vec!["a".into(), "b".into()],
            recommended: Some(1),
            reversible,
            in_scope: true,
            why: String::new(),
        };
        let held = |hold: Hold, decisions: Vec<Decision>| {
            let mut run = handed("approval", NeedsYou, Some(Why::Approval));
            run.factory.as_mut().unwrap().hold = Some(hold);
            let mut proposed = solution("One", &["api"]);
            proposed.decisions = Some(decisions);
            run.steps.get_mut("solution").unwrap().result = Some(StepResult::Solution(proposed));
            label(run)
        };
        let yours = |n| vec![decision(false); n];
        assert_eq!(held(Hold::Decisions, yours(1)), "1 decision is yours");
        assert_eq!(held(Hold::Decisions, yours(2)), "2 decisions are yours");
        // A later solution has none any more, and the approval stays theirs.
        assert_eq!(
            held(Hold::Decisions, vec![decision(true)]),
            "approve the solution"
        );
        // Nor what is not true of it.
        assert_eq!(held(Hold::Questions, vec![]), "approve the solution");
        assert_eq!(held(Hold::Discussed, vec![]), "approve the solution");
        assert_eq!(
            held(Hold::TaskChanged, vec![]),
            "the task has changed or was analysed again"
        );
        let names = vec!["web".into()];
        assert_eq!(held(Hold::Repos { names }, vec![]), "approve the solution");
        let names = vec!["web".into(), "api".into()];
        assert_eq!(
            held(Hold::Repos { names }, vec![]),
            "a repository the analysis did not pick"
        );
        let hold = Hold::Worktree {
            repo: Some("api".into()),
            message: "there".into(),
        };
        assert_eq!(held(hold, vec![]), "worktree: api");
        let mut run = handed("approval", NeedsYou, Some(Why::Approval));
        let words = vec!["migration".into()];
        run.factory.as_mut().unwrap().hold = Some(Hold::StoredData { words });
        let mut proposed = solution("A migration", &["api"]);
        proposed.decisions = Some(vec![]);
        run.steps.get_mut("solution").unwrap().result = Some(StepResult::Solution(proposed));
        assert_eq!(label(run), "stored data changes");
    }

    #[test]
    fn only_a_question_shows_the_chat() {
        let row = |why| {
            inbox(&[handed("code", NeedsYou, Some(why))], &[])
                .rows
                .remove(0)
        };
        assert_eq!(row(Why::Question).chat.as_deref(), Some("code"));
        assert_eq!(row(Why::NoBlock).chat, None);
    }

    #[test]
    fn a_task_not_handed_over_holds_nothing() {
        for run in [
            run_at("approval", NeedsYou, Some(Why::Approval)),
            run_at("solution", NeedsYou, Some(Why::Question)),
            run_at("solution", NeedsYou, Some(Why::NoBlock)),
        ] {
            let failed = chat("K-1", "solution", ChatState::Failed, true);
            let asks = chat("K-1", "solution", ChatState::NeedsYou, true);
            assert_eq!(inbox(std::slice::from_ref(&run), &[failed, asks]).rows, []);
            // The user's own does.
            let own = chat("K-1", "own", ChatState::NeedsYou, false);
            let rows = inbox(std::slice::from_ref(&run), &[own]).rows;
            assert_eq!(rows[0].kind, InboxKind::Chat);
            assert_eq!(rows[0].chat.as_deref(), Some("own"));
            // Approved by hand it holds work.
            let mut run = run;
            run.approved = Some(solution("One", &[]));
            assert_eq!(inbox(&[run], &[]).rows.len(), 1);
        }
    }

    #[test]
    fn an_agents_chat_is_told_by_its_step() {
        let limit = Some(Why::Limit { until: 5, of: None });
        let failed = [chat("K-1", "code", ChatState::Failed, true)];
        assert_eq!(
            inbox(&[handed("code", Interrupted, limit)], &failed).rows,
            []
        );
        // A talk about a step that is done, and a pipeline that was closed.
        assert_eq!(inbox(&[handed("code", Done, None)], &failed).rows.len(), 1);
        assert_eq!(inbox(&[], &failed).rows.len(), 1);
        let asks = [chat("K-1", "code", ChatState::NeedsYou, true)];
        let rows = inbox(&[handed("code", Working, None)], &asks).rows;
        assert_eq!(rows[0].kind, InboxKind::Chat);
        assert_eq!(rows[0].step.as_deref(), Some("code"));
        assert!(!rows[0].failed && inbox(&[], &failed).rows[0].failed);
    }

    #[test]
    fn one_row_for_a_task() {
        let chats = [
            chat("K-1", "b", ChatState::NeedsYou, false),
            chat("K-1", "a", ChatState::Failed, false),
        ];
        let question = handed("code", NeedsYou, Some(Why::Question));
        let rows = inbox(&[question], &chats).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, InboxKind::Pipeline);
        assert_eq!(
            rows[0].also,
            ["a chat asks for permission", "a chat failed"]
        );
        // What holds work comes before what is ready.
        let rows = inbox(&[ready()], &chats).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].kind, rows[0].chat.as_deref()),
            (InboxKind::Chat, Some("b"))
        );
        assert_eq!(rows[0].also, ["a chat failed", "ready for a pull request"]);
        let rows = inbox(&[handed("code", Working, None)], &chats).rows;
        assert_eq!(rows[0].kind, InboxKind::Chat);
    }

    #[test]
    fn the_order_of_rows() {
        let asks = |key: &str, priority: Option<&str>, since: Option<i64>| {
            let mut run = of(key, handed("code", NeedsYou, Some(Why::Question)));
            run.issue.priority = priority.map(String::from);
            let s = run.steps.get_mut("code").unwrap();
            (s.since, s.started_at) = (since, None);
            run
        };
        let mut urgent = of("K-1", ready());
        urgent.issue.priority = Some("Blocker".into());
        let runs = [
            urgent,
            asks("K-2", None, None),
            asks("K-3", None, Some(20)),
            asks("K-4", None, Some(10)),
            asks("K-6", None, Some(10)),
            asks("K-5", Some("High"), Some(30)),
        ];
        let inbox = inbox(&runs, &[]);
        assert_eq!(keys(&inbox), ["K-5", "K-4", "K-6", "K-3", "K-2", "K-1"]);
    }

    #[test]
    fn a_finished_chat_is_not_there() {
        for state in [ChatState::Finished, ChatState::Working] {
            assert_eq!(inbox(&[], &[chat("K-1", "a", state, false)]).rows, []);
        }
    }

    #[test]
    fn filed_or_done_is_gone() {
        assert_eq!(inbox(&[ready()], &[]).rows.len(), 1);
        // Looking at it is not enough.
        let mut seen = ready();
        seen.seen = true;
        assert_eq!(inbox(&[seen], &[]).rows.len(), 1);
        let mut filed = ready();
        filed.filed = Some(true);
        assert_eq!(inbox(&[filed], &[]).rows, []);
        assert_eq!(inbox(&[done(ready())], &[]).rows, []);
        // A paused pipeline of a task that is done.
        let mut paused = done(handed("code", NeedsYou, Some(Why::Question)));
        (paused.paused, paused.left_board) = (true, true);
        assert_eq!(inbox(&[paused], &[]).rows, []);
    }

    #[test]
    fn counts() {
        let mut waits = of("K-1", run_at("solution", Waiting, None));
        waits.steps.get_mut("solution").unwrap().chat = None;
        let mut paused = of("K-2", waits.clone());
        paused.paused = true;
        // It does not start in a task that is done.
        let over = done(of("K-3", waits.clone()));
        let mut checked = of("K-5", handed("approval", Waiting, None));
        checked.steps.get_mut("approval").unwrap().live.checking = true;
        let runs = [
            waits,
            paused,
            over,
            of("K-4", run_at("code", Working, None)),
            checked,
        ];
        let inbox = inbox(&runs, &[]);
        assert_eq!((inbox.working, inbox.queued), (2, 1));
    }

    #[test]
    fn the_review_has_its_words() {
        let label = |why| {
            inbox(&[handed("code", NeedsYou, Some(why))], &[]).rows[0]
                .label
                .clone()
        };
        assert_eq!(label(Why::Findings), "findings of the review");
        assert_eq!(label(Why::NoRevmux), "revmux is not installed");
        let of = |hold| label(Why::Loop { hold });
        assert_eq!(of(LoopHold::NoCommit), "no progress");
        assert_eq!(of(LoopHold::NoProgress), "no progress");
        assert_eq!(of(LoopHold::TaskChanged), "the task has changed");
    }

    #[test]
    fn what_was_found_before_the_other_check_ends_asks_nobody() {
        let run = handed("code", PipeState::Found, None);
        let all = inbox(std::slice::from_ref(&run), &[]);
        assert_eq!((all.rows.len(), all.working), (0, 1));
        let paused = Run {
            paused: true,
            ..run
        };
        assert_eq!(inbox(&[paused], &[]).working, 0);
    }

    #[test]
    fn it_is_told_how_much_is_left() {
        use crate::pipeline::findings::tests::{finding, report};
        use crate::pipeline::findings::{Severity, Stand};
        let mut run = handed("code", Working, None);
        run.scheme = Scheme::without_command();
        run.steps.insert("review".into(), run.steps["code"].clone());
        let found = ["One", "Two"].map(|title| finding(Severity::Major, title));
        run.book.take(&mut [report("api", "a", found.to_vec())]);
        let label = |run: &mut Run, why| {
            let s = run.steps.get_mut("review").unwrap();
            (s.state, s.why) = (NeedsYou, Some(why));
            super::label(run, "review")
        };
        let hold = LoopHold::Rounds;
        assert_eq!(
            label(&mut run, Why::Loop { hold }),
            "3 rounds, 2 findings left"
        );
        run.book.findings[0].stand = Stand::Fixed;
        assert_eq!(
            label(&mut run, Why::Loop { hold }),
            "3 rounds, 1 finding left"
        );
        for f in &mut run.book.findings {
            f.stand = Stand::Disputed {
                why: "No".into(),
                insists: false,
            };
        }
        assert_eq!(label(&mut run, Why::Findings), "2 disputes");
    }
}
