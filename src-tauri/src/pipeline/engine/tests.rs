use std::path::Path;

use super::*;
use crate::pipeline::agents::AgentStore;
use Action::{Accept, CheckClean, ReadCommits, Send, StopChat};
use PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};

const QUESTION: &str = "Which of the two?";
const BAD: &str = "```jirmux-result\n{\n```";
const CODE: &str = "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";
const NEEDS: &str =
    "```jirmux-result\n{\"needs_repos\": [{\"name\": \"web\", \"why\": \"the form\"}]}\n```";
const TEXT: &str = "```jirmux-result\n{\"text\": \"Looks right\"}\n```";

fn proposal(text: &str) -> String {
    format!(
        "```jirmux-result\n{{\"text\": \"{text}\", \"repos\": [{{\"name\": \"api\"}}], \"decisions\": []}}\n```"
    )
}

fn agents() -> Vec<Agent> {
    let tmp = tempfile::tempdir().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let list = store.list().unwrap();
    list.into_iter().map(|e| e.agent).collect()
}

fn run_of(scheme: Scheme) -> Run {
    let agents = agents();
    assert_eq!(scheme.check(&agents), Ok(()));
    let issue = Issue {
        key: "K-1".into(),
        summary: "Add a field".into(),
        ..Issue::default()
    };
    Run::new(issue, scheme, agents, 5, 10)
}

fn new_run() -> Run {
    run_of(Scheme::plain())
}

fn agent_step(id: &str, after: &[&str], agent: &str, result: ResultKind) -> PipeStep {
    PipeStep {
        id: id.into(),
        name: id.into(),
        after: after.iter().map(|a| a.to_string()).collect(),
        pos: [0, 0],
        kind: PipeKind::Agent {
            agent: agent.into(),
            task: "Do.".into(),
            access: None,
            result,
            receives: Vec::new(),
            repos: Vec::new(),
        },
    }
}

/// The default with more steps, `ready` after `last`.
fn with(steps: Vec<PipeStep>, last: &[&str]) -> Run {
    let mut scheme = Scheme::plain();
    scheme.steps.extend(steps);
    let ready = scheme.steps.iter_mut().find(|s| s.id == "ready").unwrap();
    ready.after = last.iter().map(|a| a.to_string()).collect();
    run_of(scheme)
}

fn two_codes() -> Run {
    let second = agent_step("code2", &["code"], "implementer", ResultKind::Code);
    let mut run = with(vec![second], &["code2"]);
    approve_first(&mut run);
    run
}

fn end(chat: &str, text: &str) -> Event {
    Event::TurnEnded(TurnEnd {
        answers: vec![said(text)],
        tokens: 10,
        ..TurnEnd::of(chat)
    })
}

fn stopped(chat: &str) -> Event {
    Event::TurnEnded(TurnEnd {
        answers: vec![said("")],
        stopped: true,
        ..TurnEnd::of(chat)
    })
}

fn fail(chat: &str, code: &str, resets_at: Option<i64>) -> Event {
    Event::TurnEnded(TurnEnd {
        answers: vec![said("")],
        error: Some(ChatError {
            resets_at,
            ..ChatError::new(code, format!("it {code}"))
        }),
        ..TurnEnd::of(chat)
    })
}

fn started(chat: &str) -> Event {
    Event::TurnStarted {
        chat: chat.into(),
        turn: 0,
    }
}

fn place(repo: &str) -> Place {
    Place {
        repo: repo.into(),
        path: format!("/w/K-1/{repo}").into(),
        start: "abc".into(),
    }
}

fn said(text: &str) -> TurnAnswer {
    read_by(text, &[])
}

fn read_by(text: &str, read: &[&str]) -> TurnAnswer {
    TurnAnswer {
        text: text.into(),
        read: read.iter().map(|id| id.to_string()).collect(),
        ran: Vec::new(),
    }
}

/// As the runner has it with a chat that takes every message. An event about a
/// turn is of the one after the last that ended, and its last answer has read
/// all that was sent, but what was `LOST`, unless a test numbers them.
fn ok(run: &mut Run, event: Event) -> Vec<Action> {
    let began = match &event {
        Event::Began { chat, .. } => Some(chat.clone()),
        _ => None,
    };
    let mut actions = untaken(run, event);
    if let Some(chat) = began {
        taken(run, &chat, 1 + ended(run, &chat));
    }
    for action in &mut actions {
        match action {
            Send { chat, what, .. } => {
                // Taken out: the tests compare the texts.
                let what = std::mem::take(what);
                take(run, chat, 1 + ended(run, chat), what);
            }
            StopChat { chat } => {
                let s = &run.steps[run.chat_step(chat).unwrap()];
                let last = ended(run, chat) + u64::from(s.live.goes_on());
                stops(run, chat, last);
            }
            _ => {}
        }
    }
    actions
}

/// `ok` without the answers to its actions: they are the test's to give.
fn untaken(run: &mut Run, mut event: Event) -> Vec<Action> {
    if let Event::TurnStarted { chat, turn } = &mut event
        && *turn == 0
    {
        *turn = 1 + ended(run, chat);
    }
    if let Event::TurnEnded(end) = &mut event
        && end.turn == 0
    {
        end.turn = 1 + ended(run, &end.chat);
        let step = run.chat_step(&end.chat).map(|id| &run.steps[id]);
        let letters = step.map_or(&[][..], |s| &s.live.letters);
        if let Some(last) = end.answers.last_mut() {
            let read = letters.iter().map(|l| l.id.clone());
            last.read = read.filter(|id| id != LOST).collect();
        }
    }
    run.apply(event, 100).unwrap()
}

fn ended(run: &Run, chat: &str) -> u64 {
    run.chat_step(chat).map_or(0, |id| run.steps[id].live.ended)
}

/// The chat has taken all that is owed, for this turn.
fn taken(run: &mut Run, chat: &str, turn: u64) {
    let what = run.steps[run.chat_step(chat).unwrap()].untold();
    take(run, chat, turn, what);
}

fn take(run: &mut Run, chat: &str, turn: u64, what: Vec<Owed>) {
    let letters = &run.steps[run.chat_step(chat).unwrap()].live.letters;
    let message = format!("{chat}-{turn}-{}", letters.len());
    sent(run, chat, message, turn, what);
}

fn sent(run: &mut Run, chat: &str, message: String, turn: u64, what: Vec<Owed>) {
    let (chat, taken) = (chat.to_string(), Taken { message, turn });
    let sent = Event::Sent { chat, taken, what };
    assert_eq!(run.apply(sent, 100), Ok(vec![]));
}

fn stops(run: &mut Run, chat: &str, turn: u64) {
    let chat = chat.to_string();
    assert_eq!(run.apply(Event::Stopping { chat, turn }, 100), Ok(vec![]));
}

/// An error, with the run as it was.
fn refused(run: &mut Run, event: Event) {
    let before = run.clone();
    assert!(!run.apply(event, 100).unwrap_err().is_empty());
    assert_eq!(*run, before);
}

fn ignored(run: &mut Run, event: Event) {
    let before = run.clone();
    assert_eq!(ok(run, event), []);
    assert_eq!(*run, before);
}

/// One whole turn; what its end leads to.
fn turn(run: &mut Run, chat: &str, text: &str) -> Vec<Action> {
    assert_eq!(ok(run, started(chat)), []);
    ok(run, end(chat, text))
}

/// The step's chat is called after it.
fn begin(run: &mut Run, step: &str) {
    assert!(run.startable().contains(&step.to_string()));
    let (step, chat) = (step.to_string(), step.to_string());
    assert_eq!(ok(run, Event::Began { step, chat }), []);
}

fn approved(version: u32) -> Event {
    Event::Approved {
        version,
        places: vec![place("api")],
        picks: Vec::new(),
    }
}

/// As approved before that was a hand-over: what is found is the user's.
fn approve_alone(run: &mut Run) {
    ok(run, approved(1));
    run.factory = None;
}

fn approve_first(run: &mut Run) {
    begin(run, "solution");
    turn(run, "solution", &proposal("One"));
    approve_alone(run);
    begin_told(run, "code");
}

/// Begins, and is in its second turn: the first one has read the task.
fn begin_told(run: &mut Run, step: &str) {
    begin(run, step);
    turn(run, step, QUESTION);
    ok(run, started(step));
}

/// In the first turn of the Implementer.
fn in_first_code() -> Run {
    let mut run = at_approval();
    ok(&mut run, approved(1));
    begin(&mut run, "code");
    ok(&mut run, started("code"));
    run
}

fn first_message(run: &Run, id: &str) -> String {
    let step = run.scheme.step(id).unwrap();
    prompts::first_message(run, step, Path::new("/a/K-1.md"))
}

fn sent_back() -> Event {
    Event::SentBack {
        comment: "Smaller, please".into(),
    }
}

/// The one message to `chat` has all the parts.
fn says(actions: &[Action], to: &str, parts: &[&str]) {
    let [Send { chat, text, .. }] = actions else {
        panic!("{actions:?}");
    };
    assert_eq!(chat, to);
    for part in parts {
        assert!(text.contains(part), "{part}: {text}");
    }
}

fn at_approval() -> Run {
    let mut run = new_run();
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    run
}

/// In the second turn of the Implementer.
fn in_code() -> Run {
    let mut run = new_run();
    approve_first(&mut run);
    run
}

fn check_of(run: &Run, step: &str) -> u32 {
    assert!(run.steps[step].live.checking);
    run.steps[step].check
}

fn clean(run: &mut Run, step: &str) -> Vec<Action> {
    let check = check_of(run, step);
    let step = step.to_string();
    let commits = run.commits.clone();
    ok(
        run,
        Event::Clean {
            step,
            check,
            commits,
            touched: Vec::new(),
        },
    )
}

fn dirty(run: &mut Run, step: &str) -> Vec<Action> {
    let event = Event::Dirty {
        step: step.into(),
        check: check_of(run, step),
        repos: vec!["api".into()],
    };
    ok(run, event)
}

fn at_ready() -> Run {
    let mut run = in_code();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    assert!(run.is_ready());
    run
}

fn is(run: &Run, step: &str, state: PipeState, why: Option<Why>) {
    let s = &run.steps[step];
    assert_eq!((s.state, &s.why), (state, &why), "{step}");
}

fn send(chat: &str, text: String) -> Action {
    Send {
        chat: chat.into(),
        text,
        what: Vec::new(),
    }
}

fn go_on(chat: &str) -> Action {
    send(chat, prompts::go_on())
}

fn stop(chat: &str) -> Action {
    StopChat { chat: chat.into() }
}

fn retry(step: &str) -> Event {
    Event::Retry { step: step.into() }
}

fn failed(message: &str) -> Option<Why> {
    Some(Why::Failed {
        message: message.into(),
    })
}

#[test]
fn a_solution_waits_for_the_approval() {
    let mut run = new_run();
    assert_eq!(run.startable(), ["solution"]);
    begin(&mut run, "solution");
    is(&run, "solution", Working, None);
    assert!(run.startable().is_empty());
    let actions = turn(&mut run, "solution", &proposal("One"));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    is(&run, "solution", Done, None);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(run.solution_version, 1);
    assert!(run.startable().is_empty());
}

#[test]
fn an_answer_without_a_block_needs_the_user() {
    let mut run = new_run();
    begin(&mut run, "solution");
    let actions = turn(&mut run, "solution", QUESTION);
    assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
    is(&run, "solution", NeedsYou, Some(Why::Question));
    // Only an answer goes on, not Continue.
    ignored(&mut run, Event::Continue);
    turn(&mut run, "solution", &proposal("One"));
    is(&run, "solution", Done, None);
}

#[test]
fn a_discussion_keeps_the_solution() {
    let mut run = at_approval();
    let result = run.steps["solution"].result.clone();
    let kept = |run: &Run| {
        is(run, "solution", Done, None);
        is(run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(run.steps["solution"].result, result);
        assert_eq!(run.solution_version, 1);
    };
    ok(&mut run, started("solution"));
    kept(&run);
    assert_eq!(ok(&mut run, end("solution", "Because.")), []);
    kept(&run);
    for event in [
        fail("solution", "died", None),
        fail("solution", "auth", None),
        fail("solution", "limit", Some(500)),
        stopped("solution"),
        end("solution", &proposal("One")),
    ] {
        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, event), []);
        kept(&run);
    }
    // A broken block goes back, but never closes the approval.
    assert!(matches!(turn(&mut run, "solution", BAD)[..], [Send { .. }]));
    assert!(matches!(turn(&mut run, "solution", BAD)[..], [Send { .. }]));
    kept(&run);

    let actions = turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    assert_eq!(run.solution_version, 2);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    ok(&mut run, approved(2));
    assert_eq!(run.approved.unwrap().text, "Two");
}

#[test]
fn a_bad_block_goes_back_twice() {
    let mut run = new_run();
    begin(&mut run, "solution");
    for _ in 0..2 {
        let actions = turn(&mut run, "solution", BAD);
        let [Send { chat, text, .. }] = &actions[..] else {
            panic!("{actions:?}");
        };
        assert_eq!(chat, "solution");
        assert!(text.contains("could not be taken"), "{text}");
        is(&run, "solution", Working, None);
    }
    let actions = turn(&mut run, "solution", BAD);
    assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
    is(&run, "solution", NeedsYou, Some(Why::NoBlock));
    // The user wrote: the count starts again.
    let actions = turn(&mut run, "solution", BAD);
    assert!(matches!(actions[..], [Send { .. }]));
}

#[test]
fn sending_back_continues_the_architect() {
    let mut run = at_approval();
    refused(
        &mut run,
        Event::SentBack {
            comment: " \n".into(),
        },
    );
    let comment = || Event::SentBack {
        comment: "Smaller, please".into(),
    };
    let actions = ok(&mut run, comment());
    assert_eq!(
        actions,
        [send(
            "solution",
            prompts::sent_back("Smaller, please", false)
        )]
    );
    assert!(prompts::sent_back("Smaller, please", false).contains("Smaller, please"));
    is(&run, "solution", Working, None);
    is(&run, "approval", Waiting, None);
    refused(&mut run, comment());
    refused(&mut run, approved(1));
    let actions = turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    assert_eq!(run.solution_version, 2);
}

#[test]
fn an_old_version_is_not_approved() {
    let mut run = at_approval();
    turn(&mut run, "solution", &proposal("Two"));
    refused(&mut run, approved(1));
    ok(&mut run, approved(2));
    // A second click.
    refused(&mut run, approved(2));
}

#[test]
fn approving_starts_the_code() {
    let mut run = at_approval();
    assert_eq!(ok(&mut run, approved(1)), []);
    assert_eq!(run.startable(), ["code"]);
    assert_eq!(run.places, [place("api")]);
    assert_eq!(run.approved.as_ref().unwrap().text, "One");
    is(&run, "approval", Done, None);
}

#[test]
fn code_is_done_only_when_clean() {
    let mut run = in_code();
    let ask = |check| CheckClean {
        step: "code".into(),
        check,
    };
    assert_eq!(ok(&mut run, end("code", CODE)), [ask(1)]);
    is(&run, "code", Working, None);
    for check in 2..4 {
        let actions = dirty(&mut run, "code");
        assert_eq!(
            actions,
            [send("code", prompts::uncommitted(&["api".into()]))]
        );
        assert_eq!(turn(&mut run, "code", CODE), [ask(check)]);
    }
    assert_eq!(dirty(&mut run, "code"), [notify(News::NeedsYou, "code")]);
    is(
        &run,
        "code",
        NeedsYou,
        failed("There are uncommitted changes in: api"),
    );
    // The user stepped in: the rounds start again.
    assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
    turn(&mut run, "code", CODE);
    assert!(matches!(dirty(&mut run, "code")[..], [Send { .. }]));
    turn(&mut run, "code", CODE);
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    is(&run, "code", Done, None);
    is(&run, "ready", Done, None);
    assert!(run.is_ready() && !run.seen);
}

#[test]
fn an_answer_to_an_older_check_is_not_taken() {
    let mut run = in_code();
    let clean_as = |check| Event::Clean {
        step: "code".into(),
        check,
        commits: Commits::new(),
        touched: Vec::new(),
    };
    ignored(&mut run, clean_as(0));
    ok(&mut run, end("code", CODE));
    // A turn began before the answer came, and ended before it was read.
    ok(&mut run, started("code"));
    ignored(&mut run, clean_as(1));
    ok(&mut run, end("code", CODE));
    ignored(&mut run, clean_as(1));
    ignored(
        &mut run,
        Event::Dirty {
            step: "code".into(),
            check: 1,
            repos: vec!["api".into()],
        },
    );
    let unread = |check| Event::CheckFailed {
        step: "code".into(),
        check,
        message: "no repository".into(),
    };
    ignored(&mut run, unread(1));
    assert_eq!(ok(&mut run, unread(2)), [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, failed("no repository"));

    let mut run = in_code();
    ok(&mut run, end("code", CODE));
    ok(&mut run, Event::Stop);
    ignored(&mut run, clean_as(1));
}

#[test]
fn one_more_repository() {
    let mut run = in_code();
    let actions = ok(&mut run, end("code", NEEDS));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    let web = WantedRepo {
        name: "web".into(),
        why: "the form".into(),
    };
    is(
        &run,
        "code",
        NeedsYou,
        Some(Why::Repos { repos: vec![web] }),
    );
    refused(&mut run, retry("code"));
    let mut other = run.clone();

    let added = || Event::ReposAdded {
        step: "code".into(),
        places: vec![place("web")],
    };
    // Those of an earlier request, say.
    let step = "code".to_string();
    let places = vec![place("docs")];
    refused(&mut run, Event::ReposAdded { step, places });
    let told = prompts::repos_added(&[place("web")]);
    assert_eq!(ok(&mut run, added()), [send("code", told)]);
    assert_eq!(run.places, [place("api"), place("web")]);
    is(&run, "code", Working, None);
    refused(&mut run, added());

    let no = || Event::ReposRefused {
        step: "code".into(),
        comment: "Not now".into(),
    };
    let told = prompts::repos_refused("Not now");
    assert_eq!(ok(&mut other, no()), [send("code", told)]);
    assert_eq!(other.places, [place("api")]);
    refused(&mut other, no());
}

#[test]
fn a_later_solution_is_only_offered() {
    let mut run = in_code();
    let actions = turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
    assert_eq!(run.offered.as_ref().unwrap().text, "Two");
    assert_eq!(run.approved.as_ref().unwrap().text, "One");
    is(&run, "code", Working, None);
    is(&run, "approval", Done, None);
    // Nor does it hold up the end.
    ok(&mut run, end("code", CODE));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    refused(&mut run, approved(1));

    let mut dropped = run.clone();
    let before = run.clone();
    assert_eq!(ok(&mut dropped, Event::OfferDropped), []);
    assert_eq!(dropped.offered, None);
    dropped.offered = before.offered.clone();
    assert_eq!(dropped, before);

    // `api` keeps the commit it started from.
    let mut api = place("api");
    api.start = "later".into();
    let event = Event::Approved {
        version: 2,
        places: vec![api, place("web")],
        picks: Vec::new(),
    };
    let actions = ok(&mut run, event);
    let places = [place("api"), place("web")];
    let two = run.approved.clone().unwrap();
    assert_eq!(two.text, "Two");
    assert_eq!(
        actions,
        [send("code", prompts::new_solution(&two, &[], &places, ""))]
    );
    assert_eq!(run.places, places);
    assert_eq!(run.offered, None);
    is(&run, "code", Working, None);
    is(&run, "ready", Waiting, None);
    assert_eq!(run.steps["code"].result, None);
    refused(&mut run, Event::OfferDropped);
    refused(&mut run, approved(2));
    // It has to report on the new one.
    turn(&mut run, "code", QUESTION);
    is(&run, "code", NeedsYou, Some(Why::Question));
}

#[test]
fn going_back_to_the_approved_solution_withdraws_the_offer() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(turn(&mut run, "solution", &proposal("One")), []);
    assert_eq!(run.offered, None);
}

#[test]
fn a_new_solution_before_the_code_began_is_in_its_first_message() {
    let mut run = at_approval();
    ok(&mut run, approved(1));
    turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(ok(&mut run, approved(2)), []);
    assert_eq!(run.startable(), ["code"]);
}

#[test]
fn a_new_solution_goes_to_one_edit_step_after_another() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin_told(&mut run, "code2");
    turn(&mut run, "solution", &proposal("Two"));
    let actions = ok(&mut run, approved(2));
    let told = |chat, run: &Run| {
        let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places, "");
        send(chat, text)
    };
    assert_eq!(actions, [stop("code2"), told("code", &run)]);
    is(&run, "code", Working, None);
    is(&run, "code2", Waiting, None);
    assert_eq!(ok(&mut run, stopped("code2")), []);
    is(&run, "code2", Waiting, None);
    turn(&mut run, "code", CODE);
    // Told in its own chat, not started like a new step.
    assert_eq!(clean(&mut run, "code"), [told("code2", &run)]);
    is(&run, "code2", Working, None);
    assert!(run.startable().is_empty());
    turn(&mut run, "code2", CODE);
    assert_eq!(clean(&mut run, "code2"), [notify(News::Ready, "ready")]);
}

#[test]
fn a_stopped_edit_step_is_told_only_after_its_end() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin_told(&mut run, "code2");
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, approved(2));
    turn(&mut run, "code", CODE);
    assert_eq!(clean(&mut run, "code"), []);
    assert!(run.startable().is_empty());
    assert!(matches!(ok(&mut run, stopped("code2"))[..], [Send { .. }]));
}

#[test]
fn continue_goes_on_with_one_edit_step_after_another() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin_told(&mut run, "code2");
    // The user wrote to the first one, and then stopped both.
    ok(&mut run, started("code"));
    assert_eq!(ok(&mut run, Event::Stop), [stop("code"), stop("code2")]);
    ok(&mut run, stopped("code"));
    ok(&mut run, stopped("code2"));
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
    is(&run, "code2", Waiting, None);
    turn(&mut run, "code", "Renamed.");
    let mut paused = run.clone();
    assert_eq!(clean(&mut run, "code"), [go_on("code2")]);
    // The user was faster: nothing is left to say.
    ok(&mut paused, Event::Pause);
    assert_eq!(clean(&mut paused, "code"), []);
    assert_eq!(ok(&mut paused, started("code2")), []);
    is(&paused, "code2", Working, None);
}

#[test]
fn a_new_solution_reaches_a_step_that_stands() {
    let offer = |run: &mut Run| {
        turn(run, "solution", &proposal("Two"));
    };
    let told = |run: &Run| {
        let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places, "");
        send("code", text)
    };
    // A limit still has to pass.
    let mut run = in_code();
    ok(&mut run, fail("code", "limit", Some(500)));
    offer(&mut run);
    assert_eq!(ok(&mut run, approved(2)), []);
    is(
        &run,
        "code",
        Interrupted,
        Some(Why::Limit {
            until: 500,
            of: None,
        }),
    );
    // Unless the user writes first: then it joins that turn.
    let mut wrote = run.clone();
    assert_eq!(ok(&mut wrote, started("code")), [told(&run)]);
    is(&wrote, "code", Working, None);
    says(&run.apply(Event::Tick, 500).unwrap(), "code", &["Two"]);

    // The stopped turn has yet to end.
    let mut run = in_code();
    offer(&mut run);
    ok(&mut run, Event::Stop);
    ok(&mut run, Event::Continue);
    assert_eq!(ok(&mut run, approved(2)), []);
    assert_eq!(ok(&mut run, stopped("code")), [told(&run)]);
}

#[test]
fn a_new_solution_waits_for_continue() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, Event::Stop);
    ok(&mut run, stopped("code"));
    assert_eq!(ok(&mut run, approved(2)), []);
    let actions = ok(&mut run, Event::Continue);
    let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places, "");
    assert_eq!(actions, [send("code", text)]);
}

#[test]
fn a_failure_is_tried_once_more() {
    for code in ["died", "error"] {
        let mut run = in_code();
        assert_eq!(ok(&mut run, fail("code", code, None)), [go_on("code")]);
        is(&run, "code", Working, None);
        ok(&mut run, started("code"));
        let actions = ok(&mut run, fail("code", code, None));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed(&format!("it {code}")));
    }
    for code in ["auth", "not_found", "folder"] {
        let mut run = in_code();
        let actions = ok(&mut run, fail("code", code, None));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed(&format!("it {code}")));
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
    }
    // Also in a step that was done.
    let mut run = at_ready();
    ok(&mut run, started("code"));
    let actions = ok(&mut run, fail("code", "died", None));
    assert_eq!(actions, [go_on("code")]);
    ok(&mut run, started("code"));
    ok(&mut run, fail("code", "died", None));
    is(&run, "code", NeedsYou, failed("it died"));
    assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
}

#[test]
fn a_first_message_that_did_not_get_there_is_sent_again() {
    let mut run = new_run();
    begin(&mut run, "solution");
    assert_eq!(ok(&mut run, fail("solution", "died", None)), []);
    assert_eq!(run.startable(), ["solution"]);
    begin(&mut run, "solution");
    let actions = ok(&mut run, fail("solution", "died", None));
    assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
}

#[test]
fn a_limit_waits_for_its_reset() {
    let limit = |until| Some(Why::Limit { until, of: None });
    let mut run = in_code();
    assert_eq!(ok(&mut run, fail("code", "limit", Some(500))), []);
    is(&run, "code", Interrupted, limit(500));
    assert_eq!(run.apply(Event::Tick, 499), Ok(vec![]));
    assert_eq!(run.apply(Event::Tick, 500), Ok(vec![go_on("code")]));
    is(&run, "code", Working, None);
    // Not a retry.
    ok(&mut run, started("code"));
    let actions = ok(&mut run, fail("code", "died", None));
    assert_eq!(actions, [go_on("code")]);
    for resets_at in [None, Some(99)] {
        ok(&mut run, started("code"));
        ok(&mut run, fail("code", "limit", resets_at));
        is(&run, "code", Interrupted, limit(1900));
        ok(&mut run, Event::Continue);
    }
    // While paused only Continue goes on.
    ok(&mut run, started("code"));
    ok(&mut run, fail("code", "limit", Some(500)));
    ok(&mut run, Event::Pause);
    assert_eq!(run.apply(Event::Tick, 600), Ok(vec![]));
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
}

#[test]
fn only_a_limit_that_names_a_model_leaves_the_others() {
    let met = |of: Option<&str>| {
        let mut run = in_code();
        let Event::TurnEnded(mut end) = fail("code", "limit", Some(500)) else {
            unreachable!()
        };
        end.error.as_mut().unwrap().limit = of.map(String::from);
        ok(&mut run, Event::TurnEnded(end));
        // Kept with the run.
        let json = serde_json::to_string(&run).unwrap();
        let run: Run = serde_json::from_str(&json).unwrap();
        assert_eq!(run.steps["code"].state, Interrupted);
        run.steps["code"].why.clone().unwrap()
    };
    for of in ["seven_day_opus", "seven_day_sonnet"] {
        assert!(!met(Some(of)).holds_everyone(499), "{of}");
    }
    for of in [
        None,
        Some("five_hour"),
        Some("seven_day"),
        Some("seven_day_overage_included"),
        Some("overage"),
        Some("one_of_tomorrow"),
    ] {
        assert!(met(of).holds_everyone(499), "{of:?}");
        assert!(!met(of).holds_everyone(500), "{of:?}");
    }
    assert!(!Why::Stopped.holds_everyone(0));
    // From before the kind was kept.
    let old: Why = serde_json::from_str(r#"{"kind":"limit","until":500}"#).unwrap();
    assert!(old.holds_everyone(499));
}

#[test]
fn a_stop_by_the_user_waits() {
    let mut run = in_code();
    assert_eq!(ok(&mut run, stopped("code")), []);
    is(&run, "code", NeedsYou, Some(Why::Stopped));
    ok(&mut run, started("code"));
    is(&run, "code", Working, None);
}

#[test]
fn pause_lets_work_end() {
    let mut run = new_run();
    ok(&mut run, Event::Pause);
    assert!(run.startable().is_empty());
    ok(&mut run, Event::Continue);
    begin(&mut run, "solution");
    ok(&mut run, Event::Pause);
    let actions = turn(&mut run, "solution", &proposal("One"));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    // The approval is a hand-over, which goes on.
    ok(&mut run, approved(1));
    assert_eq!(run.startable(), ["code"]);
    ok(&mut run, Event::Pause);
    assert!(run.startable().is_empty());
    assert_eq!(ok(&mut run, Event::Continue), []);
    assert_eq!(run.startable(), ["code"]);
}

#[test]
fn stop_interrupts() {
    let mut run = in_code();
    assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
    assert!(run.paused);
    is(&run, "code", Interrupted, Some(Why::Stopped));
    // Whatever the end says: it may have been on its way already.
    let mut late = run.clone();
    assert_eq!(ok(&mut run, stopped("code")), []);
    assert_eq!(ok(&mut late, end("code", CODE)), []);
    for run in [&mut run, &mut late] {
        is(run, "code", Interrupted, Some(Why::Stopped));
        assert_eq!(ok(run, Event::Continue), [go_on("code")]);
        assert!(!run.paused);
        is(run, "code", Working, None);
    }
}

#[test]
fn continue_waits_for_the_stopped_turn_to_end() {
    let mut run = in_code();
    ok(&mut run, Event::Stop);
    // A message sent now would be given back unread.
    assert_eq!(ok(&mut run, Event::Continue), []);
    is(&run, "code", Working, None);
    assert_eq!(ok(&mut run, stopped("code")), [go_on("code")]);
    is(&run, "code", Working, None);
    ok(&mut run, started("code"));
    ok(&mut run, stopped("code"));
    is(&run, "code", NeedsYou, Some(Why::Stopped));

    // Stopped before its turn was reported.
    let mut run = new_run();
    begin(&mut run, "solution");
    ok(&mut run, Event::Stop);
    ok(&mut run, started("solution"));
    is(&run, "solution", Interrupted, Some(Why::Stopped));
    ok(&mut run, stopped("solution"));
    is(&run, "solution", Interrupted, Some(Why::Stopped));
    // The user may go on in the chat itself.
    ok(&mut run, started("solution"));
    is(&run, "solution", Working, None);
}

#[test]
fn a_restart_keeps_what_is_done() {
    let mut run = new_run();
    begin_told(&mut run, "solution");
    let mut paused = run.clone();
    assert_eq!(ok(&mut run, Event::Restarted), [go_on("solution")]);
    is(&run, "solution", Working, None);
    ok(&mut paused, Event::Pause);
    assert_eq!(ok(&mut paused, Event::Restarted), []);
    is(&paused, "solution", Interrupted, Some(Why::Restarted));

    let mut run = in_code();
    assert_eq!(ok(&mut run, Event::Restarted), []);
    is(&run, "solution", Done, None);
    is(&run, "approval", Done, None);
    is(&run, "code", Interrupted, Some(Why::Restarted));
    assert_eq!(ok(&mut run, Event::Tick), []);
    assert!(run.startable().is_empty());
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
}

#[test]
fn a_message_after_the_end_reopens_the_code() {
    let mut run = at_ready();
    run.seen = true;
    assert_eq!(ok(&mut run, started("code")), []);
    is(&run, "code", Working, None);
    is(&run, "ready", Waiting, None);
    let actions = ok(&mut run, end("code", "Renamed."));
    assert!(matches!(actions[..], [CheckClean { .. }]));
    assert!(run.steps["code"].result.is_some());
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    assert!(run.is_ready() && !run.seen);
    // Asking for a repository is more than a remark: it has to report.
    turn(&mut run, "code", NEEDS);
    ok(
        &mut run,
        Event::ReposRefused {
            step: "code".into(),
            comment: String::new(),
        },
    );
    turn(&mut run, "code", QUESTION);
    is(&run, "code", NeedsYou, Some(Why::Question));
}

/// The end of turns a waiting message has joined.
fn joined(chat: &str, texts: &[&str]) -> Event {
    Event::TurnEnded(TurnEnd {
        answers: texts.iter().map(|text| said(text)).collect(),
        tokens: 10,
        ..TurnEnd::of(chat)
    })
}

#[test]
fn a_result_before_a_waiting_message_is_not_lost() {
    let mut run = in_code();
    let actions = ok(&mut run, joined("code", &[CODE, "You are welcome."]));
    assert!(matches!(actions[..], [CheckClean { .. }]));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

    // The last one counts, whatever is in those before it.
    let mut run = new_run();
    begin(&mut run, "solution");
    ok(&mut run, started("solution"));
    let texts = [BAD, &proposal("One"), &proposal("Two"), "Fine."];
    ok(&mut run, joined("solution", &texts));
    assert_eq!(run.to_approve(1).unwrap().text, "Two");
    // Also in a discussion.
    ok(&mut run, started("solution"));
    ok(&mut run, joined("solution", &[&proposal("Three"), "Fine."]));
    assert_eq!(run.to_approve(2).unwrap().text, "Three");

    // None at all is a question, as before.
    let mut run = in_code();
    ok(&mut run, joined("code", &["Hm.", QUESTION]));
    is(&run, "code", NeedsYou, Some(Why::Question));
}

/// Its turn has ended with this text, and the process died before it read the
/// message that waited.
fn died_after(chat: &str, text: &str) -> Event {
    let Event::TurnEnded(end) = fail(chat, "died", None) else {
        unreachable!()
    };
    Event::TurnEnded(TurnEnd {
        answers: vec![said(text)],
        tokens: 7,
        ..end
    })
}

#[test]
fn a_message_lost_between_two_turns_is_told_again() {
    let mut run = in_code();
    ok(&mut run, started("code"));
    turn(&mut run, "solution", &proposal("Two"));
    says(&ok(&mut run, approved(2)), "code", &["Two"]);
    // The code of the old solution does not make the step ready.
    let actions = ok(&mut run, died_after("code", CODE));
    says(&actions, "code", &["Two", TOLD_BEFORE]);
    is(&run, "code", Working, None);
    assert_eq!(run.steps["code"].result, None);
    // The agent answers again.
    let actions = turn(&mut run, "code", CODE);
    assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
    clean(&mut run, "code");
    assert!(run.is_ready());

    // The same with a new analysis.
    let mut run = new_run();
    begin(&mut run, "solution");
    ok(&mut run, started("solution"));
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    let actions = ok(&mut run, died_after("solution", &proposal("Old")));
    says(&actions, "solution", &["analysed again"]);
    assert_eq!(run.proposed(), None);
    turn(&mut run, "solution", &proposal("New"));
    assert_eq!(run.proposed().unwrap().text, "New");
}

#[test]
fn a_solution_said_before_a_lost_remark_counts() {
    // Nothing is sent again to a step that is done.
    let mut run = at_approval();
    ok(&mut run, started("solution"));
    ok(&mut run, died_after("solution", &proposal("Two")));
    assert_eq!(run.proposed().unwrap().text, "Two");
    is(&run, "solution", Done, None);
    // Neither is a block that cannot be read, nor what was stopped.
    ok(&mut run, started("solution"));
    assert_eq!(ok(&mut run, died_after("solution", BAD)), []);
    let Event::TurnEnded(end) = died_after("solution", &proposal("Three")) else {
        unreachable!()
    };
    ok(&mut run, started("solution"));
    let end = TurnEnd {
        error: None,
        stopped: true,
        ..end
    };
    ok(&mut run, Event::TurnEnded(end));
    assert_eq!(run.proposed().unwrap().text, "Two");
}

#[test]
fn a_result_from_before_what_jirmux_told_is_outdated() {
    // Written for the solution that another one has replaced since.
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    says(&ok(&mut run, approved(2)), "code", &["Two"]);
    let mut answered = run.clone();
    ok(&mut run, joined("code", &[CODE, QUESTION]));
    is(&run, "code", NeedsYou, Some(Why::Question));
    assert_eq!(run.steps["code"].result, None);
    // What came after it is not.
    ok(&mut answered, joined("code", &[QUESTION, CODE]));
    assert_eq!(clean(&mut answered, "code"), [notify(News::Ready, "ready")]);
    // The next turns are not marked by it.
    turn(&mut run, "code", QUESTION);
    ok(&mut run, started("code"));
    ok(&mut run, joined("code", &[CODE, "Fine."]));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

    // From an analysis that was made again.
    let mut run = new_run();
    begin_told(&mut run, "solution");
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    ok(&mut run, joined("solution", &[&proposal("One"), QUESTION]));
    is(&run, "solution", NeedsYou, Some(Why::Question));
    assert_eq!(run.solution_version, 0);
}

#[test]
fn a_remark_beside_a_running_server_ends_with_the_check() {
    let mut run = in_code();
    ok(&mut run, waits("code", CODE));
    clean(&mut run, "code");
    ok(&mut run, started("code"));
    let actions = ok(&mut run, waits("code", "Renamed."));
    assert!(matches!(actions[..], [CheckClean { .. }]));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    assert!(run.is_ready());
}

#[test]
fn a_denial_leaves_background_work_to_stop() {
    let mut run = in_code();
    let Event::TurnEnded(denied) = stopped("code") else {
        unreachable!()
    };
    let denied = TurnEnd {
        background: true,
        ..denied
    };
    ok(&mut run, Event::TurnEnded(denied));
    is(&run, "code", NeedsYou, Some(Why::Stopped));
    assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
}

#[test]
fn a_new_analysis() {
    let redone = |at| Event::AnalysisRedone { at };
    let told = || send("solution", prompts::analysis_redone(false));
    let mut run = new_run();
    assert_eq!(ok(&mut run, redone(6)), []);
    assert_eq!(run.analysis_at, 6);

    let mut run = at_approval();
    ignored(&mut run, redone(5));
    assert_eq!(ok(&mut run, redone(50)), [told()]);
    assert_eq!((run.analysis_at, run.task_changed), (50, false));
    is(&run, "solution", Working, None);
    is(&run, "approval", Waiting, None);

    // While paused it waits.
    let mut run = at_approval();
    ok(&mut run, Event::Pause);
    assert_eq!(ok(&mut run, redone(50)), []);
    is(&run, "approval", Waiting, None);
    assert_eq!(ok(&mut run, Event::Continue), [told()]);

    // The stopped turn has yet to end.
    let mut run = new_run();
    begin_told(&mut run, "solution");
    ok(&mut run, Event::Stop);
    ok(&mut run, Event::Continue);
    assert_eq!(ok(&mut run, redone(50)), []);
    assert_eq!(ok(&mut run, stopped("solution")), [told()]);

    let mut run = in_code();
    assert_eq!(ok(&mut run, redone(50)), []);
    assert!(run.task_changed);
    assert_eq!(run.analysis_at, 50);
    ignored(&mut run, redone(50));
}

#[test]
fn a_solution_of_the_new_analysis_ends_the_warning() {
    let at = |run: &mut Run, now, event| run.apply(event, now).unwrap();
    let offer = |run: &mut Run, (began, over), text: &str| {
        at(run, began, started("solution"));
        at(run, over, end("solution", &proposal(text)));
    };
    let mut run = in_code();
    at(&mut run, 200, started("solution"));
    ok(&mut run, Event::AnalysisRedone { at: 210 });
    // Begun before the analysis was there.
    at(&mut run, 220, end("solution", &proposal("Two")));
    ok(&mut run, approved(2));
    assert!(run.task_changed);
    // Kept, it changes nothing.
    offer(&mut run, (230, 240), "Three");
    ok(&mut run, Event::OfferDropped);
    assert!(run.task_changed);
    offer(&mut run, (250, 260), "Three");
    ok(&mut run, approved(4));
    assert!(!run.task_changed);
    // Proposed before, and again after the next analysis.
    offer(&mut run, (270, 280), "Four");
    ok(&mut run, Event::AnalysisRedone { at: 300 });
    assert!(run.task_changed);
    offer(&mut run, (310, 320), "Four");
    ok(&mut run, approved(5));
    assert!(!run.task_changed);
}

#[test]
fn a_deleted_chat() {
    let gone = |chat: &str| Event::ChatGone { chat: chat.into() };
    let mut run = in_code();
    ignored(&mut run, gone("solution"));
    assert_eq!(ok(&mut run, gone("code")), []);
    is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
    assert!(run.startable().is_empty());
    assert_eq!(ok(&mut run, retry("code")), []);
    assert_eq!(run.steps["code"].chat, None);
    assert_eq!(run.startable(), ["code"]);
}

#[test]
fn a_chat_jirmux_misses_is_told_to_the_user() {
    let missing = |chat: &str| Event::ChatMissing { chat: chat.into() };
    let mut run = in_code();
    ok(&mut run, started("code"));
    let actions = ok(&mut run, missing("code"));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
    assert_eq!(run.steps["code"].live.turn_since, None);
    // Told once, and not at all to who has deleted it.
    assert_eq!(ok(&mut run, missing("code")), []);
    let mut run = in_code();
    ok(
        &mut run,
        Event::ChatGone {
            chat: "code".into(),
        },
    );
    assert_eq!(ok(&mut run, missing("code")), []);
    // A step that is done needs no chat.
    ignored(&mut in_code(), missing("solution"));
}

#[test]
fn a_chat_without_its_record_is_replaced_once_deleted() {
    let mut run = in_code();
    // Not tried again by itself: it would fail the same way.
    let actions = ok(&mut run, fail("code", "no_agent", None));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, failed("it no_agent"));
    ok(
        &mut run,
        Event::ChatGone {
            chat: "code".into(),
        },
    );
    is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
    ok(&mut run, retry("code"));
    assert_eq!(run.startable(), ["code"]);
    assert_eq!(run.steps["code"].chat, None);
}

#[test]
fn a_text_from_before_the_approval_is_not_sent_to_an_edit_agent() {
    // research -> solution -> approval -> code -> notes -> last.
    let text = |id, after: &[&str]| agent_step(id, after, "architect", ResultKind::Text);
    let mut scheme = Scheme::plain();
    for step in &mut scheme.steps {
        match step.id.as_str() {
            "solution" => step.after = vec!["research".into()],
            "ready" => step.after = vec!["last".into()],
            _ => {}
        }
    }
    scheme.steps.extend([
        text("research", &["analysis"]),
        text("notes", &["code"]),
        agent_step("last", &["notes"], "implementer", ResultKind::Code),
    ]);
    let mut run = run_of(scheme);
    let said = |text: &str| {
        let text = text.into();
        Some(StepResult::Text { text })
    };
    run.steps.get_mut("research").unwrap().result = said("Found before");
    run.steps.get_mut("notes").unwrap().result = said("Found after");
    // The Architect reads it, and so does any agent that cannot write.
    assert!(first_message(&run, "solution").contains("Found before"));
    assert!(first_message(&run, "notes").contains("Found before"));
    assert!(!first_message(&run, "code").contains("Found before"));
    let last = first_message(&run, "last");
    assert!(last.contains("Found after") && !last.contains("Found before"));
}

#[test]
fn time_and_tokens_add_up() {
    let mut run = new_run();
    begin(&mut run, "solution");
    for (event, now) in [
        (started("solution"), 100),
        // Only the first one sets the clock.
        (started("solution"), 110),
        (end("solution", QUESTION), 130),
        (started("solution"), 500),
        (end("solution", &proposal("One")), 505),
    ] {
        run.apply(event, now).unwrap();
    }
    let s = &run.steps["solution"];
    assert_eq!((s.worked, s.tokens), (35, 20));
    assert_eq!((s.started_at, s.finished_at), (Some(100), Some(505)));
}

#[test]
fn serde_round_trip() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, end("code", NEEDS));
    let json = serde_json::to_string(&run).unwrap();
    assert!(!json.contains("live"));
    assert_eq!(
        serde_json::from_str::<Run>(&json).unwrap(),
        run.clone().at_rest()
    );

    // A file from before a hidden field was there.
    let mut old = serde_json::to_value(&run).unwrap();
    let step = old["steps"]["code"].as_object_mut().unwrap();
    for hidden in [
        "ran",
        "checked",
        "accepted",
        "bad_blocks",
        "dirty",
        "retried",
        "said",
        "check",
        "reopened",
        "owed",
    ] {
        assert!(step.remove(hidden).is_some(), "{hidden}");
    }
    // Those of 0.9.0.
    for gone in ["sent", "told", "cut", "overtaken", "silent", "background"] {
        step.insert(gone.into(), true.into());
    }
    assert!(old.as_object_mut().unwrap().remove("commits").is_some());
    for agent in old["agents"].as_array_mut().unwrap() {
        let agent = agent.as_object_mut().unwrap();
        assert!(agent.remove("commands").is_some());
    }
    serde_json::from_value::<Run>(old).unwrap();
}

#[test]
fn the_implementer_gets_the_solution_and_its_worktrees() {
    let run = new_run();
    let text = first_message(&run, "solution");
    for part in ["K-1: Add a field", "Propose a solution.", "/a/K-1.md"] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("Work in:"), "{text}");

    // What was proposed later and not approved is not passed on.
    let mut run = two_codes();
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    let text = first_message(&run, "code");
    for part in ["Implement the approved", "One", "- api: /w/K-1/api"] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("Two") && !text.contains("- api: All"));
    assert!(first_message(&run, "code2").contains("- api: All"));
}

#[test]
fn silence_is_told_once_a_turn() {
    let silent = || Event::Silent {
        step: "code".into(),
    };
    let mut run = in_code();
    assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
    assert!(run.steps["code"].live.silent);
    ignored(&mut run, silent());
    ok(&mut run, end("code", QUESTION));
    assert!(!run.steps["code"].live.silent);
    ignored(&mut run, silent());
}

#[test]
fn what_nobody_asked_is_refused() {
    let mut run = in_code();
    let step = || "code".to_string();
    refused(&mut run, approved(1));
    refused(&mut run, retry("code"));
    refused(&mut run, retry("solution"));
    refused(&mut run, retry("ghost"));
    refused(&mut run, Event::OfferDropped);
    let places = vec![place("web")];
    refused(
        &mut run,
        Event::ReposAdded {
            step: step(),
            places,
        },
    );
    refused(
        &mut run,
        Event::Began {
            step: step(),
            chat: "other".into(),
        },
    );
    ignored(
        &mut run,
        Event::StartFailed {
            step: step(),
            message: "late".into(),
        },
    );
    let mut run = at_approval();
    refused(&mut run, retry("approval"));
    // Chats of nobody here.
    for event in [
        started("ghost"),
        end("ghost", CODE),
        Event::ChatGone {
            chat: "ghost".into(),
        },
    ] {
        ignored(&mut run, event);
    }
}

#[test]
fn a_failed_start_can_be_tried_again() {
    let mut run = new_run();
    let event = Event::StartFailed {
        step: "solution".into(),
        message: "no claude".into(),
    };
    assert_eq!(ok(&mut run, event), [notify(News::NeedsYou, "solution")]);
    is(&run, "solution", NeedsYou, failed("no claude"));
    ok(&mut run, retry("solution"));
    assert_eq!(run.startable(), ["solution"]);
}

#[test]
fn a_step_starts_when_all_before_it_are_done() {
    let read = |id, after: &[&str]| agent_step(id, after, "architect", ResultKind::Text);
    let steps = vec![
        read("risks", &["approval"]),
        read("review", &["code", "risks"]),
    ];
    let mut run = with(steps, &["review"]);
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    ok(&mut run, approved(1));
    // Side by side.
    assert_eq!(run.startable(), ["code", "risks"]);
    begin(&mut run, "code");
    begin(&mut run, "risks");
    turn(&mut run, "code", CODE);
    clean(&mut run, "code");
    assert!(run.startable().is_empty());
    assert_eq!(turn(&mut run, "risks", TEXT), []);
    assert_eq!(run.startable(), ["review"]);
    // The code works again: what it leads to waits.
    ok(&mut run, started("code"));
    assert!(run.startable().is_empty());
}

#[test]
fn ready_waits_for_a_step_far_before_it() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin(&mut run, "code2");
    turn(&mut run, "code2", CODE);
    clean(&mut run, "code2");
    assert!(run.is_ready());
    ok(&mut run, started("code"));
    assert!(!run.is_ready());
    ok(&mut run, end("code", "Done."));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
}

#[test]
fn a_discussion_does_not_send_a_bad_block_back_for_ever() {
    let mut run = at_approval();
    // Every answer to what jirmux sends is as bad.
    let sends = (0..20).take_while(|_| !turn(&mut run, "solution", BAD).is_empty());
    assert_eq!(sends.count(), 2);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    // The turn after the last one was the user's: it may go back again.
    let mut run = at_approval();
    for left in [1, 1, 0, 1] {
        assert_eq!(turn(&mut run, "solution", BAD).len(), left);
    }
}

#[test]
fn a_stop_also_ends_a_discussion() {
    let mut run = at_approval();
    assert_eq!(ok(&mut run.clone(), Event::Stop), []);
    // Just sent by jirmux.
    let mut sent = run.clone();
    turn(&mut sent, "solution", BAD);
    assert_eq!(ok(&mut sent, Event::Stop), [stop("solution")]);

    ok(&mut run, started("solution"));
    assert_eq!(ok(&mut run, Event::Stop), [stop("solution")]);
    is(&run, "solution", Done, None);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    // The user's comment waits for the end.
    assert_eq!(ok(&mut run, sent_back()), []);
    let actions = ok(&mut run, stopped("solution"));
    says(&actions, "solution", &["Smaller, please"]);
}

/// `Two` is approved while the code works on `One`.
fn told_two(mut run: Run) -> Run {
    turn(&mut run, "solution", &proposal("Two"));
    says(&ok(&mut run, approved(2)), "code", &["Two"]);
    run
}

#[test]
fn a_new_solution_is_told_until_a_turn_has_read_it() {
    let mut run = told_two(in_code());
    ok(&mut run, Event::Stop);
    ok(&mut run, stopped("code"));
    // It may have read it, and begun.
    let parts = ["Two", "go on from where you stopped"];
    says(&ok(&mut run, Event::Continue), "code", &parts);

    let mut run = told_two(in_code());
    ok(&mut run, Event::Restarted);
    // Also from the file.
    let json = serde_json::to_string(&run).unwrap();
    let mut run: Run = serde_json::from_str(&json).unwrap();
    says(&ok(&mut run, Event::Continue), "code", &["Two"]);

    // What was wrong with a block about the old one is of no interest.
    let mut run = in_code();
    ok(&mut run, end("code", BAD));
    ok(&mut run, stopped("code"));
    turn(&mut run, "solution", &proposal("Two"));
    let actions = ok(&mut run, approved(2));
    says(&actions, "code", &["Two"]);
    assert!(!format!("{actions:?}").contains("could not be taken"));

    let mut run = told_two(in_code());
    ok(&mut run, fail("code", "limit", Some(500)));
    says(&run.apply(Event::Tick, 500).unwrap(), "code", &["Two"]);

    let mut run = told_two(at_ready());
    ok(&mut run, started("code"));
    ok(&mut run, fail("code", "not_found", None));
    says(&ok(&mut run, retry("code")), "code", &["Two"]);
    // Read at last: from here on it only goes on.
    turn(&mut run, "code", QUESTION);
    assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);

    // The first turn had not ended either: the first message says it.
    let mut run = told_two(in_first_code());
    ok(&mut run, Event::Stop);
    ok(&mut run, stopped("code"));
    assert_eq!(ok(&mut run, Event::Continue), []);
    assert_eq!(run.startable(), ["code"]);
    assert!(first_message(&run, "code").contains("Two"));
}

#[test]
fn what_the_user_answered_is_told_until_a_turn_has_read_it() {
    let step = || "code".to_string();
    let mut run = in_code();
    ok(&mut run, end("code", NEEDS));
    let mut refusal = run.clone();
    let places = vec![place("web")];
    ok(
        &mut run,
        Event::ReposAdded {
            step: step(),
            places,
        },
    );
    ok(&mut run, started("code"));
    let actions = ok(&mut run, fail("code", "error", None));
    says(&actions, "code", &["were added", "/w/K-1/web"]);

    let comment = "Not now".into();
    ok(
        &mut refusal,
        Event::ReposRefused {
            step: step(),
            comment,
        },
    );
    ok(&mut refusal, stopped("code"));
    says(&ok(&mut refusal, retry("code")), "code", &["Not now"]);

    let mut run = at_approval();
    ok(&mut run, sent_back());
    let deleted = run.clone();
    ok(&mut run, started("solution"));
    let actions = ok(&mut run, fail("solution", "error", None));
    says(&actions, "solution", &["Smaller, please"]);

    // A new chat knows neither the comment nor what it is about, even when
    // the old one had read it.
    let mut read = deleted.clone();
    turn(&mut read, "solution", QUESTION);
    for mut run in [deleted, read] {
        let chat = "solution".into();
        ok(&mut run, Event::ChatGone { chat });
        ok(&mut run, retry("solution"));
        assert_eq!(run.startable(), ["solution"]);
        for _ in 0..2 {
            let text = first_message(&run, "solution");
            assert!(text.contains("Smaller, please"), "{text}");
            assert!(text.contains("One"), "{text}");
            // The runner asks for the text after this.
            let (step, chat) = ("solution".into(), "new".into());
            let _ = run.apply(Event::Began { step, chat }, 100);
        }
    }
}

#[test]
fn the_task_is_told_until_a_turn_has_read_it() {
    // The start is reported even when `claude` could not be run.
    let mut run = in_first_code();
    ok(&mut run, fail("code", "not_found", None));
    assert_eq!(ok(&mut run, retry("code")), []);
    assert_eq!(run.startable(), ["code"]);
    assert_eq!(run.steps["code"].chat.as_deref(), Some("code"));

    // Tried once more by itself, with the same message.
    let mut run = in_first_code();
    assert_eq!(ok(&mut run, fail("code", "died", None)), []);
    assert_eq!(run.startable(), ["code"]);
    begin(&mut run, "code");
    ok(&mut run, started("code"));
    let actions = ok(&mut run, fail("code", "died", None));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    // The user writes to an agent that never got its task, and is told
    // what it says. Only Try again sends the task.
    let actions = turn(&mut run, "code", QUESTION);
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, Some(Why::Question));
    assert!(run.startable().is_empty());
    ok(&mut run, retry("code"));
    assert_eq!(run.startable(), ["code"]);
    assert!(first_message(&run, "code").contains(TOLD_BEFORE));

    let mut run = in_first_code();
    ok(&mut run, Event::Restarted);
    assert_eq!(ok(&mut run, Event::Continue), []);
    assert_eq!(run.startable(), ["code"]);

    // The user had it read the task; a new solution it cannot know of.
    let mut run = in_first_code();
    ok(&mut run, fail("code", "auth", None));
    ok(&mut run, started("code"));
    let mut knows = run.clone();
    let actions = ok(&mut knows, end("code", CODE));
    assert!(matches!(actions[..], [CheckClean { .. }]));
    clean(&mut knows, "code");
    let actions = turn(&mut knows, "code", "Renamed.");
    assert!(matches!(actions[..], [CheckClean { .. }]));
    turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(ok(&mut run, approved(2)), []);
    says(&ok(&mut run, end("code", CODE)), "code", &["Two"]);
    assert!(run.startable().is_empty());
}

const TOLD_BEFORE: &str = "You may have been told this before";

/// First turns that were cut, each in a way of its own; the user may write.
fn cut_in_the_first_turn(step: &str) -> Vec<Run> {
    let first = || match step {
        "code" => in_first_code(),
        _ => {
            let mut run = new_run();
            begin(&mut run, step);
            ok(&mut run, started(step));
            run
        }
    };
    let mut in_chat = first();
    ok(&mut in_chat, stopped(step));
    let mut paused = first();
    ok(&mut paused, Event::Pause);
    ok(&mut paused, stopped(step));
    let mut by_stop = first();
    ok(&mut by_stop, Event::Stop);
    ok(&mut by_stop, stopped(step));
    // Waits for its start again, which the pause holds up.
    let mut waits = first();
    ok(&mut waits, Event::Pause);
    ok(&mut waits, fail(step, "died", None));
    is(&waits, step, Waiting, None);
    let mut restarted = first();
    ok(&mut restarted, Event::Restarted);
    vec![in_chat, paused, by_stop, waits, restarted]
}

#[test]
fn a_question_after_a_cut_first_turn_reaches_the_user() {
    for (step, block) in [("solution", proposal("One")), ("code", CODE.into())] {
        for run in cut_in_the_first_turn(step) {
            let mut asks = run.clone();
            let actions = turn(&mut asks, step, QUESTION);
            assert_eq!(actions, [notify(News::NeedsYou, step)], "{step}");
            is(&asks, step, NeedsYou, Some(Why::Question));
            ok(&mut asks, Event::Tick);
            assert!(asks.startable().is_empty());
            // What it never read goes out when the user says so.
            let mut retried = asks.clone();
            ok(&mut retried, retry(step));
            ok(&mut asks, Event::Continue);
            ok(&mut retried, Event::Continue);
            for run in [asks, retried] {
                assert_eq!(run.startable(), [step]);
                assert!(first_message(&run, step).contains(TOLD_BEFORE));
            }

            let mut ends = run;
            turn(&mut ends, step, &block);
            if step == "code" {
                clean(&mut ends, step);
            }
            is(&ends, step, Done, None);
        }
    }
}

#[test]
fn a_question_from_a_step_that_waits_for_another_reaches_the_user() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin_told(&mut run, "code2");
    ok(&mut run, started("code"));
    ok(&mut run, end("code2", BAD));
    is(&run, "code2", Waiting, None);
    let actions = turn(&mut run, "code2", QUESTION);
    assert_eq!(actions, [notify(News::NeedsYou, "code2")]);
    is(&run, "code2", NeedsYou, Some(Why::Question));
    // Written to again, it is still not told to work beside the first.
    assert_eq!(ok(&mut run, started("code2")), []);
    assert!(!run.steps["code2"].owed.is_empty());
    ok(&mut run, end("code2", QUESTION));
    is(&run, "code2", NeedsYou, Some(Why::Question));
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    says(
        &ok(&mut run, Event::Continue),
        "code2",
        &["could not be taken"],
    );
}

fn not_taken(chat: &str) -> Event {
    Event::NotTaken {
        chat: chat.into(),
        error: ChatError::new("error", "it died"),
    }
}

const LOST: &str = "lost";

/// The process dies as it is sent what the event leads to; what that leads to.
/// The end of a turn that runs is still to come.
fn lost(run: &mut Run, event: Event) -> Vec<Action> {
    let actions = untaken(run, event);
    let [Send { chat, what, .. }] = &actions[..] else {
        panic!("{actions:?}");
    };
    let turn = 1 + ended(run, chat);
    sent(run, chat, LOST.into(), turn, what.clone());
    if run.steps[run.chat_step(chat).unwrap()]
        .live
        .turn_since
        .is_some()
    {
        return Vec::new();
    }
    untaken(run, fail(chat, "died", None))
}

/// The code never got the solution that was approved last.
fn lost_two() -> Run {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(lost(&mut run, approved(2)), []);
    is(&run, "code", Working, None);
    run
}

#[test]
fn a_message_lost_in_a_turn_is_told_after_its_end() {
    // A question it asks without having read it is asked too early.
    for ended in [
        end("code", CODE),
        end("code", QUESTION),
        fail("code", "died", None),
    ] {
        let mut run = lost_two();
        says(&ok(&mut run, ended), "code", &["Two"]);
        is(&run, "code", Working, None);
    }
    // Not again and again.
    let mut run = lost_two();
    let again = lost(&mut run, end("code", QUESTION));
    assert_eq!(again, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, failed("it died"));
    // A stop waits for the end of the turn all the same.
    let mut run = lost_two();
    ok(&mut run, Event::Stop);
    assert_eq!(ok(&mut run, Event::Continue), []);
    says(&ok(&mut run, stopped("code")), "code", &["Two"]);
}

#[test]
fn a_lost_message_is_not_forgotten_when_another_is_on_its_way() {
    let mut run = at_approval();
    ok(&mut run, started("solution"));
    assert_eq!(lost(&mut run, sent_back()), []);
    let turn = 1 + ended(&run, "solution");
    // Its end is still to be applied when the next message is sent.
    untaken(&mut run, Event::AnalysisRedone { at: 900 });
    taken(&mut run, "solution", turn + 1);
    let id = run.steps["solution"].live.letters[1].id.clone();
    let end = Event::TurnEnded(end_of(turn, "solution", "Hm.", &[]));
    assert_eq!(untaken(&mut run, end), []);
    is(&run, "solution", Working, None);
    let end = Event::TurnEnded(end_of(turn + 1, "solution", QUESTION, &[&id]));
    says(&untaken(&mut run, end), "solution", &["Smaller, please"]);
    is(&run, "solution", Working, None);
}

#[test]
fn a_lost_message_of_the_users_is_no_failure() {
    // The process died before it read what the user wrote in the turn: the
    // chat keeps that, and the answer counts.
    let in_turn = || {
        let mut run = in_code();
        ok(&mut run, started("code"));
        run
    };
    let mut run = in_turn();
    let actions = untaken(&mut run, end("code", CODE));
    assert!(matches!(actions[..], [CheckClean { .. }]));
    let mut run = in_turn();
    let actions = untaken(&mut run, end("code", QUESTION));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, Some(Why::Question));
    assert!(!run.steps["code"].retried);
}

#[test]
fn a_message_lost_outside_a_turn_is_a_failure() {
    let mut run = in_code();
    let again = lost(&mut run, end("code", BAD));
    says(&again, "code", &["could not be taken"]);
    is(&run, "code", Working, None);
    let news = [notify(News::NeedsYou, "code")];
    assert_eq!(untaken(&mut run, not_taken("code")), news);
    is(&run, "code", NeedsYou, failed("it died"));
    let actions = ok(&mut run, retry("code"));
    says(&actions, "code", &["could not be taken"]);

    // The first message is the runner's to send again.
    let mut run = new_run();
    let began = || {
        let (step, chat) = ("solution".into(), "solution".into());
        Event::Began { step, chat }
    };
    untaken(&mut run, began());
    assert_eq!(untaken(&mut run, not_taken("solution")), []);
    is(&run, "solution", Waiting, None);
    untaken(&mut run, began());
    let news = [notify(News::NeedsYou, "solution")];
    assert_eq!(untaken(&mut run, not_taken("solution")), news);
    is(&run, "solution", NeedsYou, failed("it died"));
}

#[test]
fn a_message_refused_in_a_turn_needs_the_user() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    untaken(&mut run, approved(2));
    let chat = "code".into();
    let error = ChatError::new("no_agent", "it is nobody's");
    let refused = Event::NotTaken { chat, error };
    assert_eq!(ok(&mut run, refused), [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, failed("it is nobody's"));
}

#[test]
fn a_message_lost_in_a_discussion_holds_nothing_up() {
    // Nothing runs any more, so there is nothing to stop.
    let mut run = at_approval();
    ok(&mut run, started("solution"));
    assert_eq!(lost(&mut run, end("solution", BAD)), []);
    is(&run, "solution", Done, None);
    assert_eq!(ok(&mut run, Event::Stop), []);
    ok(&mut run, Event::Continue);
    // What the step itself is told is not lost.
    let again = lost(&mut run, sent_back());
    says(&again, "solution", &["Smaller, please"]);

    // The same, sent while the discussion runs.
    let mut run = at_approval();
    ok(&mut run, started("solution"));
    assert_eq!(lost(&mut run, sent_back()), []);
    let actions = ok(&mut run, end("solution", &proposal("One")));
    says(&actions, "solution", &["Smaller, please"]);
}

/// The end of the turn `turn`, whose last answer has read `read`.
fn end_of(turn: u64, chat: &str, text: &str, read: &[&str]) -> TurnEnd {
    TurnEnd {
        turn,
        answers: vec![read_by(text, read)],
        ..TurnEnd::saying(chat, text)
    }
}

/// `Two` is sent to the code for this turn, by the id
/// `code-<turn>-0`; the second one runs.
fn two_for_turn(turn_of: u64) -> Run {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    says(&untaken(&mut run, approved(2)), "code", &["Two"]);
    taken(&mut run, "code", turn_of);
    run
}

#[test]
fn an_end_that_comes_late_is_no_answer_to_a_new_solution() {
    // The turn was over before the solution was sent, its end not yet told.
    for text in [CODE, QUESTION, BAD, NEEDS] {
        let mut run = two_for_turn(3);
        let late = Event::TurnEnded(end_of(2, "code", text, &[]));
        assert_eq!(untaken(&mut run, late), [], "{text}");
        is(&run, "code", Working, None);
        assert_eq!(run.steps["code"].result, None);
        let (chat, turn) = ("code".to_string(), 3);
        untaken(&mut run, Event::TurnStarted { chat, turn });
        let end = Event::TurnEnded(end_of(3, "code", CODE, &["code-3-0"]));
        assert!(matches!(untaken(&mut run, end)[..], [CheckClean { .. }]));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    }
}

#[test]
fn a_message_that_was_not_read_is_told_again() {
    let mut run = two_for_turn(2);
    let end = Event::TurnEnded(end_of(2, "code", CODE, &[]));
    says(&untaken(&mut run, end), "code", &["Two"]);
    assert_eq!(run.steps["code"].result, None);
}

#[test]
fn a_message_that_waits_is_not_sent_twice() {
    // The turn has failed, and the next one reads the message.
    let mut run = two_for_turn(2);
    let failed = Event::TurnEnded(TurnEnd {
        error: Some(ChatError::new("error", "it failed")),
        waiting: vec!["code-2-0".into()],
        ..end_of(2, "code", "", &[])
    });
    assert_eq!(untaken(&mut run, failed), []);
    is(&run, "code", Working, None);
    let end = Event::TurnEnded(end_of(3, "code", CODE, &["code-2-0"]));
    assert!(matches!(untaken(&mut run, end)[..], [CheckClean { .. }]));
}

#[test]
fn a_letter_says_only_the_solution_it_was_written_with() {
    let mut run = two_for_turn(2);
    turn(&mut run, "solution", &proposal("Three"));
    let actions = untaken(&mut run, approved(3));
    says(&actions, "code", &["Three"]);
    // It is lost, and only the one with `Two` was read.
    untaken(&mut run, not_taken("code"));
    let end = Event::TurnEnded(end_of(2, "code", CODE, &["code-2-0"]));
    says(&untaken(&mut run, end), "code", &["Three"]);
}

#[test]
fn a_result_of_the_turn_that_read_the_news_outlives_a_remark() {
    let mut run = two_for_turn(2);
    let end = TurnEnd {
        answers: vec![read_by(CODE, &["code-2-0"]), read_by("Fine.", &["users"])],
        ..end_of(2, "code", "", &[])
    };
    let actions = untaken(&mut run, Event::TurnEnded(end));
    assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
}

#[test]
fn a_stop_that_comes_as_the_turn_ends_is_still_a_stop() {
    // Both the start and the end of the last turn were on their way.
    let ends = [
        end_of(3, "code", CODE, &["code-3-0"]),
        TurnEnd {
            error: Some(ChatError::new("not_found", "no claude")),
            ..end_of(3, "code", "", &[])
        },
    ];
    for end in ends {
        let mut run = two_for_turn(3);
        untaken(&mut run, Event::TurnEnded(end_of(2, "code", "Hm.", &[])));
        assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
        stops(&mut run, "code", 3);
        let (chat, turn) = ("code".to_string(), 3);
        assert_eq!(untaken(&mut run, Event::TurnStarted { chat, turn }), []);
        assert_eq!(untaken(&mut run, Event::TurnEnded(end)), []);
        is(&run, "code", Interrupted, Some(Why::Stopped));
        assert_eq!(ok(&mut run, Event::Continue).len(), 1);
        is(&run, "code", Working, None);
    }
    // Its end had been applied: there is nothing to wait for.
    let mut run = two_for_turn(2);
    let end = end_of(2, "code", QUESTION, &["code-2-0"]);
    untaken(&mut run, Event::TurnEnded(end));
    ok(&mut run, started("code"));
    assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
    stops(&mut run, "code", 2);
    assert_eq!(run.steps["code"].live.stopping, None);
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
}

#[test]
fn what_was_on_its_way_at_a_restart_may_have_been_told() {
    let after = |run: Run| {
        let json = serde_json::to_string(&run).unwrap();
        let mut run: Run = serde_json::from_str(&json).unwrap();
        assert_eq!(ok(&mut run, Event::Restarted), []);
        run
    };
    let mut run = after(two_for_turn(2));
    is(&run, "code", Interrupted, Some(Why::Restarted));
    let told = ["Two", TOLD_BEFORE];
    says(&ok(&mut run, Event::Continue), "code", &told);
    // The task too: `claude` may have begun with it.
    let mut run = after(in_first_code());
    assert_eq!(ok(&mut run, Event::Continue), []);
    assert_eq!(run.startable(), ["code"]);
    assert!(first_message(&run, "code").contains(TOLD_BEFORE));
    // A step that owes nothing is told nothing more, nor is one that is done.
    let run = after(in_code());
    assert_eq!(run.steps["code"].owed, []);
    assert_eq!(run.steps["solution"].owed, []);
}

#[test]
fn a_stop_counts_the_turns_of_a_new_chat_or_process_anew() {
    // Two turns have ended before.
    let before = || {
        let mut run = in_code();
        ok(&mut run, end("code", QUESTION));
        assert_eq!(run.steps["code"].live.ended, 2);
        run
    };
    let mut restarted = before();
    ok(&mut restarted, Event::Restarted);
    let mut replaced = before();
    let chat = "code".into();
    ok(&mut replaced, Event::ChatGone { chat });
    ok(&mut replaced, retry("code"));
    let (step, chat) = ("code".into(), "code".into());
    untaken(&mut replaced, Event::Began { step, chat });
    for mut run in [restarted, replaced] {
        let (chat, turn) = ("code".to_string(), 1);
        untaken(&mut run, Event::TurnStarted { chat, turn });
        assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
        stops(&mut run, "code", 1);
        assert_eq!(run.steps["code"].live.stopping, Some(1));
        assert_eq!(untaken(&mut run, Event::Continue), []);
    }
}

#[test]
fn a_letter_whose_turn_never_starts_does_not_hang_the_step() {
    let waits = || {
        let mut run = two_for_turn(2);
        let failed = TurnEnd {
            error: Some(ChatError::new("error", "it failed")),
            waiting: vec!["code-2-0".into()],
            ..end_of(2, "code", "", &[])
        };
        assert_eq!(untaken(&mut run, Event::TurnEnded(failed)), []);
        run
    };
    // The process has died.
    let mut run = waits();
    let actions = untaken(&mut run, fail("code", "died", None));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    says(&ok(&mut run, retry("code")), "code", &["Two"]);
    // Or it only says nothing more.
    let mut run = waits();
    let step = "code".into();
    let news = ok(&mut run, Event::Silent { step });
    assert_eq!(news, [notify(News::Silent, "code")]);
}

#[test]
fn a_failed_correction_leaves_nothing_owed_to_a_step_that_is_done() {
    let mut run = at_approval();
    turn(&mut run, "solution", BAD);
    ok(&mut run, started("solution"));
    ok(&mut run, fail("solution", "limit", Some(500)));
    is(&run, "solution", Done, None);
    let actions = ok(&mut run, sent_back());
    assert_eq!(
        actions,
        [send(
            "solution",
            prompts::sent_back("Smaller, please", false)
        )]
    );
}

#[test]
fn a_silent_chat_is_heard_again() {
    let mut run = in_first_code();
    let step = || "code".to_string();
    let silent = || Event::Silent { step: step() };
    assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
    ignored(&mut run, silent());
    assert_eq!(ok(&mut run, Event::Heard { step: step() }), []);
    assert!(!run.steps["code"].live.silent);
    assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
}

#[test]
fn a_silent_step_goes_on_after_a_stop() {
    // Claude never starts what jirmux told it last.
    let mut run = told_two(in_code());
    let step = "code".to_string();
    let news = ok(&mut run, Event::Silent { step });
    assert_eq!(news, [notify(News::Silent, "code")]);
    assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
    is(&run, "code", Interrupted, Some(Why::Stopped));
    ok(&mut run, stopped("code"));
    assert!(!run.steps["code"].live.silent);
    says(&ok(&mut run, Event::Continue), "code", &["Two"]);
    is(&run, "code", Working, None);
}

#[test]
fn a_cut_turn_that_worked_has_read_its_task() {
    let worked = |stopped: bool| {
        let error = (!stopped).then(|| ChatError::new("died", "it died"));
        Event::TurnEnded(TurnEnd {
            error,
            stopped,
            tokens: 7,
            ..TurnEnd::of("code")
        })
    };
    let mut run = in_first_code();
    assert_eq!(ok(&mut run, worked(false)), [go_on("code")]);
    let mut run = in_first_code();
    ok(&mut run, worked(true));
    assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
    let mut run = in_first_code();
    ok(&mut run, Event::Stop);
    ok(&mut run, worked(true));
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
    // The rest may not have been read.
    let mut run = told_two(in_first_code());
    ok(&mut run, worked(true));
    says(&ok(&mut run, retry("code")), "code", &["Two", TOLD_BEFORE]);
}

#[test]
fn repositories_added_later_undo_a_refusal() {
    let mut run = in_code();
    ok(&mut run, end("code", NEEDS));
    let (step, comment) = ("code".to_string(), "Not now".to_string());
    ok(&mut run, Event::ReposRefused { step, comment });
    turn(&mut run, "code", NEEDS);
    let refused = run.clone();
    let (step, places) = ("code".to_string(), vec![place("web")]);
    ok(&mut run, Event::ReposAdded { step, places });
    for (mut run, told) in [(run, false), (refused, true)] {
        let chat = "code".into();
        ok(&mut run, Event::ChatGone { chat });
        ok(&mut run, retry("code"));
        assert_eq!(first_message(&run, "code").contains("Not now"), told);
    }
}

#[test]
fn nothing_sent_makes_two_edit_steps_work_at_once() {
    let mut run = two_codes();
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    begin_told(&mut run, "code2");
    let blocked = |run: &Run| {
        is(run, "code", Working, None);
        is(run, "code2", Waiting, None);
        assert!(run.startable().is_empty());
    };
    let freed = |run: &mut Run, part: &str| {
        ok(run, end("code", "Renamed."));
        says(&clean(run, "code"), "code2", &[part]);
    };

    // The user writes to the first one while the second works.
    let mut bad = run.clone();
    ok(&mut bad, started("code"));
    assert_eq!(ok(&mut bad, end("code2", BAD)), []);
    blocked(&bad);
    freed(&mut bad, "could not be taken");

    let mut unclean = run.clone();
    ok(&mut unclean, end("code2", CODE));
    ok(&mut unclean, started("code"));
    assert_eq!(dirty(&mut unclean, "code2"), []);
    blocked(&unclean);
    freed(&mut unclean, "uncommitted changes in: api");

    ok(&mut run, end("code2", NEEDS));
    ok(&mut run, started("code"));
    let mut refusal = run.clone();
    let step = || "code2".to_string();
    let places = vec![place("web")];
    let added = Event::ReposAdded {
        step: step(),
        places,
    };
    assert_eq!(ok(&mut run, added), []);
    blocked(&run);
    freed(&mut run, "/w/K-1/web");
    let comment = "Not now".into();
    let refused = Event::ReposRefused {
        step: step(),
        comment,
    };
    assert_eq!(ok(&mut refusal, refused), []);
    blocked(&refusal);
    freed(&mut refusal, "Not now");
}

#[test]
fn a_dropped_solution_can_be_offered_again() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    // Said again, it is the same offer.
    assert_eq!(turn(&mut run, "solution", &proposal("Two")), []);
    ok(&mut run, Event::OfferDropped);
    let actions = turn(&mut run, "solution", &proposal("Two"));
    assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
    assert_eq!(run.offered.as_ref().unwrap().text, "Two");
    let version = run.solution_version;
    says(&ok(&mut run, approved(version)), "code", &["Two"]);
}

#[test]
fn a_stop_waits_for_the_end_of_its_own_turn() {
    // The end of the turn before the new solution was still on its way.
    let mut run = two_for_turn(3);
    assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
    stops(&mut run, "code", 3);
    assert_eq!(untaken(&mut run, Event::Continue), []);
    let late = Event::TurnEnded(end_of(2, "code", CODE, &[]));
    assert_eq!(untaken(&mut run, late), []);
    is(&run, "code", Working, None);
    let own = Event::TurnEnded(TurnEnd {
        stopped: true,
        ..end_of(3, "code", "", &["code-3-0"])
    });
    says(&untaken(&mut run, own), "code", &["Two", TOLD_BEFORE]);
}

/// The turn is over, but not the work it has started.
fn waits(chat: &str, text: &str) -> Event {
    let Event::TurnEnded(end) = end(chat, text) else {
        unreachable!()
    };
    Event::TurnEnded(TurnEnd {
        background: true,
        ..end
    })
}

/// The Implementer has ended its turn, and its subagent works.
fn in_background() -> Run {
    let mut run = in_code();
    assert_eq!(ok(&mut run, waits("code", "I wait for the subagent")), []);
    run
}

#[test]
fn a_step_works_on_while_its_background_work_runs() {
    let mut run = in_background();
    is(&run, "code", Working, None);
    assert_eq!(run.steps["code"].live.turn_since, None);
    // Claude wakes by itself, more than once.
    assert_eq!(turn_with(&mut run, waits("code", "One is left")), []);
    is(&run, "code", Working, None);
    // Paused, it is waited for as any work.
    ok(&mut run, Event::Pause);
    ok(&mut run, started("code"));
    assert!(!run.steps["code"].live.background);
    ok(&mut run, end("code", CODE));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

    // Without anything left it is a question.
    let mut run = in_background();
    assert_eq!(
        turn(&mut run, "code", QUESTION),
        [notify(News::NeedsYou, "code")]
    );
    is(&run, "code", NeedsYou, Some(Why::Question));
}

fn turn_with(run: &mut Run, end: Event) -> Vec<Action> {
    assert_eq!(ok(run, started("code")), []);
    ok(run, end)
}

#[test]
fn background_work_does_not_hold_up_a_result() {
    let mut run = in_code();
    ok(&mut run, waits("code", CODE));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    let mut run = in_code();
    says(&ok(&mut run, waits("code", BAD)), "code", &["again"]);
    let mut run = in_code();
    ok(&mut run, waits("code", NEEDS));
    assert!(run.asked_for_repos("code").is_ok());
}

#[test]
fn a_turn_claude_starts_is_not_the_users() {
    let mut run = in_code();
    for _ in 0..SEND_BACK {
        says(&ok(&mut run, end("code", BAD)), "code", &["again"]);
        ok(&mut run, started("code"));
    }
    ok(&mut run, waits("code", "I wait"));
    assert_eq!(
        turn(&mut run, "code", BAD),
        [notify(News::NeedsYou, "code")]
    );
    is(&run, "code", NeedsYou, Some(Why::NoBlock));
}

#[test]
fn silent_background_work_is_a_question() {
    let silent = || Event::Silent {
        step: "code".into(),
    };
    let mut run = in_background();
    assert_eq!(ok(&mut run, silent()), [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, Some(Why::Question));
    ignored(&mut run, silent());
    // It has come to an end after all.
    ok(&mut run, started("code"));
    is(&run, "code", Working, None);
    ok(&mut run, end("code", CODE));
    assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
}

#[test]
fn background_work_is_stopped() {
    let stop = [StopChat {
        chat: "code".into(),
    }];
    let mut run = in_background();
    assert_eq!(ok(&mut run, Event::Stop), stop);
    is(&run, "code", Interrupted, Some(Why::Stopped));
    // Nothing is sent to a chat that is about to be stopped.
    let mut early = run.clone();
    assert_eq!(ok(&mut early, Event::Continue), []);
    assert_eq!(ok(&mut early, stopped("code")), [go_on("code")]);
    assert_eq!(ok(&mut run, stopped("code")), []);
    is(&run, "code", Interrupted, Some(Why::Stopped));
    assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);

    // In its chat.
    let mut run = in_background();
    assert_eq!(ok(&mut run, stopped("code")), []);
    is(&run, "code", NeedsYou, Some(Why::Stopped));
    assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);

    // Also of a step that waits for the user, or is done.
    let mut run = in_background();
    ok(
        &mut run,
        Event::Silent {
            step: "code".into(),
        },
    );
    assert_eq!(ok(&mut run, Event::Stop), stop);
    let mut run = in_code();
    ok(&mut run, waits("code", CODE));
    clean(&mut run, "code");
    assert_eq!(ok(&mut run, Event::Stop), stop);
    assert_eq!(ok(&mut run, stopped("code")), []);
    assert!(run.is_ready());
    assert_eq!(ok(&mut run, Event::Stop), []);
}

#[test]
fn background_work_ends_with_its_process() {
    let mut run = in_background();
    assert_eq!(ok(&mut run, fail("code", "died", None)), [go_on("code")]);

    let mut run = in_background();
    assert_eq!(ok(&mut run, Event::Restarted), []);
    is(&run, "code", Interrupted, Some(Why::Restarted));
    assert!(!run.steps["code"].live.background);

    let mut run = in_background();
    let chat = "code".to_string();
    ok(&mut run, Event::ChatGone { chat });
    is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
    assert!(!run.steps["code"].live.background);
}

// ---- the test plan and its check ----

const PLAN: &str = "```jirmux-result\n{\"points\": [{\"repo\": \"api\", \"check\": \"Empty is refused\"}, {\"repo\": \"api\", \"check\": \"Old names stay\"}]}\n```";
const OTHER_PLAN: &str =
    "```jirmux-result\n{\"points\": [{\"repo\": \"api\", \"check\": \"Long is refused\"}]}\n```";
const PASSED: &str = "```jirmux-result\n{\"points\": [{\"id\": 1, \"verdict\": \"passed\", \"test\": \"TestA\"}, {\"id\": 2, \"verdict\": \"passed\", \"test\": \"TestB\"}]}\n```";
const MISSING: &str = "```jirmux-result\n{\"points\": [{\"id\": 1, \"verdict\": \"passed\", \"test\": \"TestA\"}, {\"id\": 2, \"verdict\": \"missing\", \"note\": \"Only new names\"}]}\n```";

fn at(commit: &str) -> Commits {
    Commits::from([("api".into(), commit.into())])
}

/// Approved: Unit QA and the Implementer are both in their second turn.
fn in_both() -> Run {
    let mut run = run_of(Scheme::without_review());
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    approve_alone(&mut run);
    assert_eq!(run.startable(), ["test-plan", "code"]);
    begin_told(&mut run, "test-plan");
    begin_told(&mut run, "code");
    run
}

/// The step's end, with everything committed at `commit`.
fn clean_at(run: &mut Run, step: &str, commit: &str) -> Vec<Action> {
    let event = Event::Clean {
        step: step.into(),
        check: check_of(run, step),
        commits: at(commit),
        touched: Vec::new(),
    };
    ok(run, event)
}

/// A turn of the check that has run the tests, up to the look at the files.
fn checks(run: &mut Run, text: &str) {
    ok(run, started("test-check"));
    let Event::TurnEnded(mut end) = end("test-check", text) else {
        unreachable!();
    };
    end.answers[0].ran = vec![Ran {
        command: "cd /w/K-1/api && go test ./...".into(),
        ok: true,
    }];
    let actions = ok(run, Event::TurnEnded(end));
    assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
}

fn begin_check(run: &mut Run) {
    assert_eq!(run.startable(), ["test-check"]);
    let (step, chat) = ("test-check".to_string(), "test-check".to_string());
    assert_eq!(ok(run, Event::Began { step, chat }), [ReadCommits]);
}

/// Code is done at `a`, and the check has begun.
fn in_check() -> Run {
    let mut run = in_both();
    says(
        &ok(&mut run, end("test-plan", PLAN)),
        "code",
        &["1. api: Empty is refused", "2. api: Old names stay"],
    );
    ok(&mut run, end("code", CODE));
    assert_eq!(clean_at(&mut run, "code", "a"), []);
    assert_eq!(run.startable(), ["test-check"]);
    begin_check(&mut run);
    run
}

/// The check has found that a test is missing.
fn with_findings() -> Run {
    let mut run = in_check();
    checks(&mut run, MISSING);
    assert_eq!(
        clean_at(&mut run, "test-check", "a"),
        [notify(News::NeedsYou, "test-check")]
    );
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    assert_eq!(run.findings_to("test-check"), Some("Implementer"));
    run
}

fn of(step: &str) -> String {
    step.into()
}

// ---- code that changes stored data ----

fn touched(file: &str) -> Touched {
    Touched {
        repo: "api".into(),
        file: file.into(),
        sign: "DROP TABLE a".into(),
    }
}

/// As one whose solution the user approved after the hand-over.
fn in_both_handed() -> Run {
    let mut run = in_both();
    run.factory = Some(HandOver {
        at: 1,
        analysis_at: 5,
        hold: Some(Hold::Decisions),
        fixes: false,
    });
    ok(&mut run, end("test-plan", PLAN));
    run
}

/// The Implementer ends, with these files changed.
fn code_with(run: &mut Run, files: &[&str]) -> Vec<Action> {
    ok(run, end("code", CODE));
    let event = Event::Clean {
        step: of("code"),
        check: check_of(run, "code"),
        commits: at("a"),
        touched: files.iter().map(|f| touched(f)).collect(),
    };
    ok(run, event)
}

fn seen_data() -> Event {
    Event::StoredDataSeen { step: of("code") }
}

#[test]
fn code_that_changes_stored_data_waits_before_the_checks() {
    let mut run = in_both_handed();
    assert!(run.looks_for_data("code") && !run.looks_for_data("test-check"));
    let actions = code_with(&mut run, &["1.sql"]);
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    let files = vec![touched("1.sql")];
    is(&run, "code", NeedsYou, Some(Why::StoredData { files }));
    assert_eq!(run.startable(), Vec::<String>::new());
    // A restart does not let it through.
    ok(&mut run, Event::Restarted);
    assert_eq!(run.startable(), Vec::<String>::new());
    assert_eq!(ok(&mut run, seen_data()), []);
    is(&run, "code", Done, None);
    assert_eq!(run.startable(), ["test-check"]);
    refused(&mut run, seen_data());
}

#[test]
fn the_same_files_are_not_asked_about_twice() {
    let mut run = in_both_handed();
    code_with(&mut run, &["1.sql"]);
    ok(&mut run, seen_data());
    ok(&mut run, started("code"));
    assert_eq!(code_with(&mut run, &["1.sql"]), []);
    is(&run, "code", Done, None);
    ok(&mut run, started("code"));
    code_with(&mut run, &["1.sql", "2.sql"]);
    // Only what is new.
    let files = vec![touched("2.sql")];
    is(&run, "code", NeedsYou, Some(Why::StoredData { files }));
}

#[test]
fn what_came_meanwhile_is_told_first() {
    let mut run = in_both_handed();
    code_with(&mut run, &["1.sql"]);
    ok(&mut run, started("test-plan"));
    ok(&mut run, end("test-plan", OTHER_PLAN));
    is(
        &run,
        "code",
        NeedsYou,
        Some(Why::StoredData {
            files: vec![touched("1.sql")],
        }),
    );
    says(&ok(&mut run, seen_data()), "code", &["Long is refused"]);
    is(&run, "code", Working, None);
}

#[test]
fn not_without_a_hand_over() {
    let mut run = in_both();
    ok(&mut run, end("test-plan", PLAN));
    assert!(!run.looks_for_data("code"));
    assert_eq!(code_with(&mut run, &["1.sql"]), []);
    is(&run, "code", Done, None);
}

#[test]
fn a_task_is_ready_once_its_tests_are_checked() {
    let mut run = in_check();
    let first = first_message(&run, "test-check");
    for part in ["api: /w/K-1/api, from abc", "1. api: Empty is refused"] {
        assert!(first.contains(part), "{first}");
    }
    checks(&mut run, PASSED);
    assert!(!run.is_ready());
    assert_eq!(
        clean_at(&mut run, "test-check", "a"),
        [notify(News::Ready, "ready")]
    );
    assert!(run.is_ready() && !run.steps["test-check"].accepted);
}

#[test]
fn code_waits_for_the_plan_and_reports_again() {
    let mut run = in_both();
    assert_eq!(ok(&mut run, end("code", CODE)), []);
    is(&run, "code", Waiting, None);
    assert_eq!(run.waits_for("code"), Some(WaitsFor::TestPlan));
    assert_eq!(run.startable(), [""; 0]);
    // A remark of the user's changes nothing of that.
    assert_eq!(turn(&mut run, "code", "Sure."), []);
    is(&run, "code", Waiting, None);
    let actions = ok(&mut run, end("test-plan", PLAN));
    says(&actions, "code", &["Empty is refused"]);
    is(&run, "code", Working, None);
    assert_eq!(turn(&mut run, "code", CODE).len(), 1);
    clean_at(&mut run, "code", "a");
    is(&run, "code", Done, None);
}

#[test]
fn a_result_from_before_the_plan_was_read_is_asked_for_again() {
    let mut run = in_both();
    untaken(&mut run, end("test-plan", PLAN));
    // The code was done before the plan could be sent.
    says(
        &ok(&mut run, end("code", CODE)),
        "code",
        &["Empty is refused"],
    );
    is(&run, "code", Working, None);
}

#[test]
fn a_plan_that_is_ready_first_is_in_the_first_message() {
    let mut run = run_of(Scheme::without_review());
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    ok(&mut run, approved(1));
    begin(&mut run, "test-plan");
    assert_eq!(turn(&mut run, "test-plan", PLAN), []);
    let first = first_message(&run, "code");
    assert_eq!(first.matches("Empty is refused").count(), 1, "{first}");
    // It has begun, and is told of a change alone.
    begin_told(&mut run, "code");
    assert_eq!(turn(&mut run, "test-plan", PLAN), []);
    let actions = turn(&mut run, "test-plan", OTHER_PLAN);
    says(&actions, "code", &["Long is refused"]);
}

#[test]
fn a_plan_changed_later_reopens_the_code_and_the_check() {
    let mut run = in_check();
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "a");
    let actions = turn(&mut run, "test-plan", OTHER_PLAN);
    says(&actions, "code", &["Long is refused"]);
    is(&run, "test-check", Waiting, None);
    assert!(!run.is_ready());
    turn(&mut run, "code", CODE);
    // At the same commits: the plan is another one all the same.
    let actions = clean_at(&mut run, "code", "a");
    assert_eq!(actions[0], ReadCommits);
    says(
        &actions[1..],
        "test-check",
        &["no longer counts", "Long is"],
    );
}

#[test]
fn a_plan_without_points_needs_no_check() {
    let mut run = in_both();
    let none = "```jirmux-result\n{\"points\": [], \"text\": \"Only configs\"}\n```";
    ok(&mut run, end("test-plan", none));
    ok(&mut run, end("code", CODE));
    assert_eq!(
        clean_at(&mut run, "code", "a"),
        [notify(News::Ready, "ready")]
    );
    assert!(run.steps["test-check"].chat.is_none());
    // Until it has some.
    turn(&mut run, "test-plan", PLAN);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    assert_eq!(run.startable(), ["test-check"]);
}

#[test]
fn a_plan_about_another_repository_is_sent_back() {
    let mut run = in_both();
    let bad = PLAN.replace("api", "web");
    says(
        &ok(&mut run, end("test-plan", &bad)),
        "test-plan",
        &["`web`"],
    );
    assert_eq!(run.test_plan(), None);
    turn(&mut run, "test-plan", &bad);
    turn(&mut run, "test-plan", &bad);
    assert!(matches!(
        &run.steps["test-plan"].why,
        Some(Why::Failed { message }) if message.contains("`web`")
    ));
}

#[test]
fn a_check_without_proof_is_sent_back() {
    let mut run = in_check();
    let actions = turn(&mut run, "test-check", PASSED);
    assert_eq!(actions.len(), 1);
    says(&actions, "test-check", &["no test command that counts ran"]);
    // What ran in a turn before counts too.
    checks(&mut run, "I ran them.\n```jirmux-result\n{\"points\": []}\n```".replace("[]", "[{\"id\": 1, \"verdict\": \"passed\", \"test\": \"A\"}, {\"id\": 2, \"verdict\": \"passed\", \"test\": \"B\"}]").as_str());
    clean_at(&mut run, "test-check", "a");
    assert!(run.is_ready());
}

#[test]
fn findings_go_to_the_implementer_and_all_is_checked_again() {
    let mut run = with_findings();
    let step = of("test-check");
    let actions = ok(&mut run, Event::SendFindings { step });
    let parts = ["2. api: Old names stay: no test checks it; Only new names"];
    assert_eq!(run.findings_to("test-check"), None);
    says(&actions, "code", &parts);
    is(&run, "code", Working, None);
    is(&run, "test-check", Waiting, None);
    turn(&mut run, "code", CODE);
    let actions = clean_at(&mut run, "code", "b");
    says(&actions[1..], "test-check", &["no longer counts"]);
    // What ran before does not count.
    let actions = turn(&mut run, "test-check", PASSED);
    says(&actions, "test-check", &["no test command that counts ran"]);
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "b");
    assert!(run.is_ready());
}

#[test]
fn an_implementer_who_changes_nothing_leaves_the_findings() {
    let mut run = with_findings();
    let step = of("test-check");
    ok(&mut run, Event::SendFindings { step });
    turn(&mut run, "code", CODE);
    assert_eq!(
        clean_at(&mut run, "code", "a"),
        [notify(News::NeedsYou, "test-check")]
    );
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
}

#[test]
fn findings_can_be_accepted_or_checked_again() {
    let mut run = with_findings();
    let step = of("test-check");
    let actions = ok(&mut run, Event::AcceptFindings { step: step.clone() });
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(run.steps["test-check"].accepted);
    refused(&mut run, Event::SendFindings { step: step.clone() });
    refused(&mut run, Event::AcceptFindings { step });
    // A remark to the Implementer that changes nothing leaves it so.
    turn(&mut run, "code", "You are welcome.");
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready() && run.steps["test-check"].accepted);
    // One that does has all checked again.
    turn(&mut run, "code", "Done.");
    let actions = clean_at(&mut run, "code", "b");
    says(&actions[1..], "test-check", &["no longer counts"]);
    assert!(!run.is_ready());

    let mut run = with_findings();
    let step = of("test-check");
    let actions = ok(&mut run, Event::Retry { step });
    assert_eq!(actions[0], ReadCommits);
    says(&actions[1..], "test-check", &["no longer counts"]);
    assert_eq!(run.steps["test-check"].result, None);
}

#[test]
fn a_question_about_the_findings_leaves_them() {
    let mut run = with_findings();
    assert_eq!(ok(&mut run, started("test-check")), [ReadCommits]);
    is(&run, "test-check", Working, None);
    ok(&mut run, end("test-check", "Because of that."));
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    ok(&mut run, started("test-check"));
    ok(&mut run, stopped("test-check"));
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    // Stopped here: Continue brings them back, and asks nobody.
    ok(&mut run, started("test-check"));
    ok(&mut run, Event::Stop);
    ok(&mut run, stopped("test-check"));
    is(&run, "test-check", Interrupted, Some(Why::Stopped));
    assert_eq!(
        ok(&mut run, Event::Continue),
        [notify(News::NeedsYou, "test-check")]
    );
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
}

#[test]
fn code_that_changed_under_the_check_was_not_checked() {
    let mut run = in_check();
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "b");
    let failed = |run: &Run, part: &str| match &run.steps["test-check"].why {
        Some(Why::Failed { message }) => assert!(message.contains(part), "{message}"),
        why => panic!("{why:?}"),
    };
    failed(&run, "New commits came while it worked, in: api");
    let step = of("test-check");
    let actions = ok(&mut run, Event::Retry { step: step.clone() });
    says(&actions[1..], "test-check", &["no longer counts"]);
    checks(&mut run, PASSED);
    // It cannot put it right itself.
    assert_eq!(
        dirty(&mut run, "test-check"),
        [notify(News::NeedsYou, "test-check")]
    );
    failed(&run, "Files changed while it worked, in: api");
    ok(&mut run, Event::Retry { step });
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "b");
    assert!(run.is_ready());
}

#[test]
fn commits_made_before_the_check_are_checked() {
    let mut run = in_check();
    // The answer to `ReadCommits`.
    ok(&mut run, Event::Commits(at("mine"), Ok(Vec::new())));
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "mine");
    assert!(run.is_ready());
}

#[test]
fn a_remark_to_the_implementer_stops_the_check() {
    let mut run = in_check();
    turn(&mut run, "test-check", QUESTION);
    ok(&mut run, started("test-check"));
    let actions = ok(&mut run, started("code"));
    assert!(matches!(&actions[..], [StopChat { chat }] if chat == "test-check"));
    is(&run, "test-check", Waiting, None);
    ok(&mut run, stopped("test-check"));
    assert_eq!(run.startable(), [""; 0]);
    ok(&mut run, end("code", "Fixed a typo."));
    let actions = clean_at(&mut run, "code", "b");
    says(&actions[1..], "test-check", &["no longer counts"]);
}

#[test]
fn a_new_solution_has_the_tests_planned_anew() {
    let mut run = in_check();
    turn(&mut run, "solution", &proposal("Two"));
    let actions = ok(&mut run, approved(2));
    let to = |chat: &str| {
        let mut sent = actions.iter();
        sent.any(|a| matches!(a, Send { chat: c, text, .. } if c == chat && text.contains("Two")))
    };
    assert!(to("test-plan") && to("code"), "{actions:?}");
    is(&run, "test-check", Waiting, None);
    turn(&mut run, "code", CODE);
    is(&run, "code", Waiting, None);
    says(&turn(&mut run, "test-plan", PLAN), "code", &["Empty is"]);
}

/// Ready at `a`; then the code is changed, and the check is asked for anew.
fn in_recheck() -> Run {
    let mut run = in_check();
    checks(&mut run, PASSED);
    clean_at(&mut run, "test-check", "a");
    assert!(run.is_ready());
    turn(&mut run, "code", "Done.");
    let actions = clean_at(&mut run, "code", "b");
    says(&actions[1..], "test-check", &["no longer counts"]);
    run
}

#[test]
fn an_old_verdict_does_not_outlive_a_change() {
    let mut run = in_recheck();
    turn(&mut run, "test-check", "All is well.");
    is(&run, "test-check", NeedsYou, Some(Why::Question));

    let mut run = in_recheck();
    for _ in 0..=SEND_BACK {
        turn(&mut run, "test-check", PASSED);
    }
    let why = &run.steps["test-check"].why;
    assert!(matches!(why, Some(Why::Failed { .. })), "{why:?}");
    let step = of("test-check");
    ok(&mut run, Event::Retry { step });
    is(&run, "test-check", Working, None);

    let mut run = in_recheck();
    turn(&mut run, "test-check", QUESTION);
    ok(&mut run, started("test-check"));
    ok(&mut run, stopped("test-check"));
    is(&run, "test-check", NeedsYou, Some(Why::Stopped));
}

#[test]
fn a_reopened_check_owes_a_result_after_a_change() {
    for through_code in [false, true] {
        let mut run = in_check();
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "a");
        ok(&mut run, started("test-check"));
        if through_code {
            ok(&mut run, started("code"));
            ok(&mut run, stopped("test-check"));
            ok(&mut run, end("code", "Done."));
            clean_at(&mut run, "code", "b");
        } else {
            ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
            // The one of the user's.
            ok(&mut run, end("test-check", "Because."));
            ok(&mut run, started("test-check"));
        }
        ok(&mut run, end("test-check", "All is well."));
        is(&run, "test-check", NeedsYou, Some(Why::Question));
    }
}

#[test]
fn a_question_in_a_paused_run_leaves_what_was_accepted() {
    let mut run = with_findings();
    let step = of("test-check");
    ok(&mut run, Event::AcceptFindings { step });
    ok(&mut run, started("code"));
    ok(&mut run, Event::Pause);
    ok(&mut run, end("code", "Because."));
    clean_at(&mut run, "code", "a");
    is(&run, "test-check", Waiting, None);
    assert_eq!(ok(&mut run, started("test-check")), [ReadCommits]);
    ok(&mut run, end("test-check", "Because of that."));
    assert!(run.is_ready() && run.steps["test-check"].accepted);
}

#[test]
fn a_check_cut_by_a_restart_is_told_of_the_change() {
    let mut run = in_check();
    ok(&mut run, started("test-check"));
    let mut run = run.at_rest();
    ok(&mut run, Event::Restarted);
    ok(&mut run, started("code"));
    ok(&mut run, Event::Continue);
    ok(&mut run, end("code", "Done."));
    clean_at(&mut run, "code", "b");
    assert_eq!(run.startable(), ["test-check"]);
    let first = first_message(&run, "test-check");
    assert!(first.contains("no longer counts"), "{first}");
    assert!(!first.contains("where you stopped"), "{first}");
}

#[test]
fn a_check_cut_in_its_first_turn_is_told_of_new_commits() {
    // By a restart.
    let mut run = in_check();
    ok(&mut run, started("test-check"));
    let mut run = run.at_rest();
    ok(&mut run, Event::Restarted);
    ok(&mut run, Event::Continue);
    begin_check(&mut run);
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    says(&actions[1..], "test-check", &["no longer counts"]);

    // By the death of its process, twice; then the user writes to it.
    let mut run = in_check();
    for again in [true, false] {
        ok(&mut run, started("test-check"));
        let Event::TurnEnded(mut end) = fail("test-check", "died", None) else {
            unreachable!();
        };
        end.answers = vec![TurnAnswer {
            ran: vec![Ran {
                command: "cd /w/K-1/api && go test".into(),
                ok: true,
            }],
            ..TurnAnswer::default()
        }];
        ok(&mut run, Event::TurnEnded(end));
        assert_eq!(run.steps["test-check"].ran.len(), 1);
        if again {
            begin_check(&mut run);
        }
    }
    ok(&mut run, started("test-check"));
    ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    assert_eq!(run.steps["test-check"].ran, []);
    let actions = ok(&mut run, end("test-check", PASSED));
    let looks = |a: &Action| matches!(a, CheckClean { .. });
    assert!(!actions.iter().any(looks), "{actions:?}");
    assert!(!run.is_ready());
    assert!(first_message(&run, "test-check").contains("no longer counts"));
}

#[test]
fn a_check_put_off_in_its_first_turn_is_told_why() {
    for plan_changes in [false, true] {
        let mut run = in_check();
        ok(&mut run, started("test-check"));
        if plan_changes {
            turn(&mut run, "test-plan", OTHER_PLAN);
        } else {
            ok(&mut run, started("code"));
        }
        is(&run, "test-check", Waiting, None);
        // It had read its task by then.
        let Event::TurnEnded(mut end) = stopped("test-check") else {
            unreachable!();
        };
        end.tokens = 10;
        ok(&mut run, Event::TurnEnded(end));
        turn(&mut run, "code", CODE);
        let actions = clean_at(&mut run, "code", "b");
        let plan = ["Empty is refused", "Long is refused"][usize::from(plan_changes)];
        says(&actions[1..], "test-check", &["no longer counts", plan]);
        let text = prompts::owed(&run, "test-check", &[Owed::Recheck, Owed::GoOn]);
        assert!(!text.contains("where you stopped"), "{text}");
    }
}

#[test]
fn commits_made_while_the_check_stood_are_checked() {
    let mut run = in_check();
    ok(&mut run, started("test-check"));
    let Event::TurnEnded(mut end) = fail("test-check", "limit", Some(500)) else {
        unreachable!();
    };
    end.tokens = 10;
    end.answers = vec![TurnAnswer {
        ran: vec![Ran {
            command: "cd /w/K-1/api && go test".into(),
            ok: true,
        }],
        ..TurnAnswer::default()
    }];
    ok(&mut run, Event::TurnEnded(end));
    assert_eq!(run.steps["test-check"].ran.len(), 1);
    run.apply(Event::Tick, 600).unwrap();
    is(&run, "test-check", Working, None);
    // The same ones change nothing.
    assert_eq!(ok(&mut run, Event::Commits(at("a"), Ok(Vec::new()))), []);
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    says(&actions[1..], "test-check", &["no longer counts"]);
    assert_eq!(run.steps["test-check"].ran, []);

    // The user puts right by hand what was found, and says so in the chat.
    let mut run = with_findings();
    ok(&mut run, started("test-check"));
    let actions = ok(&mut run, Event::Commits(at("mine"), Ok(Vec::new())));
    says(&actions[1..], "test-check", &["no longer counts"]);
    assert_eq!(run.steps["test-check"].result, None);
}

#[test]
fn an_accepted_check_outlives_a_restart_of_the_code() {
    let mut run = with_findings();
    let step = of("test-check");
    ok(&mut run, Event::AcceptFindings { step });
    ok(&mut run, started("code"));
    let mut run = run.at_rest();
    ok(&mut run, Event::Restarted);
    ok(&mut run, Event::Continue);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready() && run.steps["test-check"].accepted);
}

#[test]
fn an_answer_in_the_chat_of_a_check_put_off_asks_nobody() {
    let mut run = in_recheck();
    turn(&mut run, "test-check", QUESTION);
    ok(&mut run, started("code"));
    is(&run, "test-check", Waiting, None);
    assert_eq!(turn(&mut run, "test-check", "Because."), []);
    is(&run, "test-check", Waiting, None);
}

#[test]
fn code_with_a_new_solution_to_make_does_not_wait_for_the_plan() {
    let mut run = in_both();
    turn(&mut run, "solution", &proposal("Two"));
    turn(&mut run, "code", CODE);
    assert_eq!(run.waits_for("code"), Some(WaitsFor::TestPlan));
    ok(&mut run, Event::Pause);
    ok(&mut run, approved(2));
    assert_eq!(run.waits_for("code"), Some(WaitsFor::Continue));
}

#[test]
fn points_added_to_an_empty_plan_are_checked_without_receives() {
    let mut run = in_both();
    for step in &mut run.scheme.steps {
        if let PipeKind::Agent { receives, .. } = &mut step.kind {
            receives.clear();
        }
    }
    let none = "```jirmux-result\n{\"points\": [], \"text\": \"Only configs\"}\n```";
    turn(&mut run, "test-plan", none);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready());
    turn(&mut run, "test-plan", PLAN);
    assert!(!run.is_ready());
    assert_eq!(run.startable(), ["test-check"]);
}

#[test]
fn a_plan_held_by_a_limit_is_told_the_new_solution_after_it() {
    let mut run = in_both();
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, fail("test-plan", "limit", Some(500)));
    let actions = ok(&mut run, approved(2));
    let to_plan = |a: &Action| matches!(a, Send { chat, .. } if chat == "test-plan");
    assert!(!actions.iter().any(to_plan), "{actions:?}");
    assert_eq!(run.steps["test-plan"].state, Interrupted);
    assert_eq!(run.steps["test-plan"].owed, [Owed::Solution]);
}

#[test]
fn only_test_commands_are_kept_and_each_once() {
    let mut run = in_check();
    for _ in 0..2 {
        checks(&mut run, MISSING);
        clean_at(&mut run, "test-check", "a");
    }
    assert_eq!(run.steps["test-check"].ran.len(), 1);
}

#[test]
fn a_restart_leaves_the_check_for_continue() {
    let mut run = with_findings().at_rest();
    ok(&mut run, Event::Restarted);
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    let mut run = in_check().at_rest();
    ok(&mut run, Event::Restarted);
    is(&run, "test-check", Interrupted, Some(Why::Restarted));
    // What stands in `run.json` is what was there.
    let json = serde_json::to_string(&run).unwrap();
    assert_eq!(serde_json::from_str::<Run>(&json).unwrap(), run.at_rest());
}

#[test]
fn findings_reach_a_new_chat_of_the_implementer() {
    let mut run = with_findings();
    let chat = of("code");
    ok(&mut run, Event::ChatGone { chat: chat.clone() });
    let step = of("test-check");
    untaken(&mut run, Event::SendFindings { step });
    ok(&mut run, Event::ChatMissing { chat });
    is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
    ok(&mut run, Event::Retry { step: of("code") });
    assert_eq!(run.startable(), ["code"]);
    let first = first_message(&run, "code");
    assert!(first.contains("Only new names"), "{first}");
}

/// The block of a research; a point is settled when `agreed` is not empty.
fn research(text: &str, points: &[(u32, &str)]) -> String {
    let points = points.iter().map(|(id, agreed)| {
        serde_json::json!({"id": id, "question": format!("Q{id}?"), "agreed": agreed})
    });
    let points: Vec<_> = points.collect();
    let json = serde_json::json!({"text": text, "points": points, "summary": "S"});
    format!("```jirmux-result\n{json}\n```")
}

fn analytics() -> Run {
    let mut run = run_of(Scheme::analytics());
    run.issue.kind = TaskKind::Analytics;
    run
}

/// The research of one open point waits for the user, who has not asked for it.
fn researched() -> Run {
    let mut run = analytics();
    begin(&mut run, "research");
    let actions = turn(&mut run, "research", &research("One", &[(1, "")]));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    run
}

fn research_accepted(version: u32) -> Event {
    Event::ResearchAccepted { version }
}

fn accepted_research() -> Run {
    let mut run = researched();
    let actions = ok(&mut run, research_accepted(1));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    run
}

#[test]
fn only_the_user_accepts_a_research() {
    let mut run = researched();
    assert!(!run.counts_for_user());
    // Handed over it only counts: no rule looks at it, and what is on the
    // screen is not told as news.
    assert_eq!(ok(&mut run, Event::HandOver), []);
    assert!(run.counts_for_user());
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    refused(&mut run, research_accepted(2));
    refused(&mut run, approved(1));
    let actions = ok(&mut run, research_accepted(1));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(run.is_ready() && run.places.is_empty() && run.approved.is_none());
    refused(&mut run, research_accepted(1));
    // The user's click is a hand-over by itself.
    assert!(accepted_research().factory.is_some());
    // Handed over while it is made: the same end.
    let mut run = analytics();
    ok(&mut run, Event::HandOver);
    begin(&mut run, "research");
    let actions = turn(&mut run, "research", &research("One", &[]));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
}

#[test]
fn a_research_goes_on_in_its_chat() {
    let mut run = accepted_research();
    // A mere talk, and the same said again.
    turn(&mut run, "research", QUESTION);
    turn(&mut run, "research", &research("One", &[(1, "")]));
    assert!(run.is_ready() && run.solution_version == 1);
    let actions = turn(
        &mut run,
        "research",
        &research("Two", &[(1, "Yes"), (2, "")]),
    );
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    assert!(!run.is_ready() && run.solution_version == 2);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    // Another one while the user looks.
    let actions = turn(
        &mut run,
        "research",
        &research("Three", &[(1, "Yes"), (2, "")]),
    );
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    refused(&mut run, research_accepted(2));
    ok(&mut run, research_accepted(3));
    assert!(run.is_ready());
    assert_eq!(run.filed, Some(false));
}

#[test]
fn a_research_is_sent_back() {
    let mut run = researched();
    let actions = ok(&mut run, sent_back());
    let told = prompts::sent_back("Smaller, please", true);
    assert_eq!(actions, [send("research", told)]);
    is(&run, "approval", Waiting, None);
}

#[test]
fn a_research_keeps_its_points() {
    let mut run = researched();
    // In a discussion: what there is stays.
    let actions = turn(&mut run, "research", &research("Two", &[(2, "")]));
    let [Send { text, .. }] = &actions[..] else {
        panic!("{actions:?}");
    };
    assert!(text.contains("`points` has lost 1"), "{text}");
    assert_eq!(run.research().unwrap().text, "One");
    // The user is told when it goes on so, also of one that was accepted.
    for (mut run, turns) in [(run.clone(), 2), (accepted_research(), 3)] {
        for _ in 0..turns {
            turn(&mut run, "research", &research("Two", &[(2, "")]));
        }
        let why = &run.steps["research"].why;
        assert!(matches!(why, Some(Why::Failed { .. })), "{why:?}");
        assert!(!run.is_ready() && !run.is("approval", NeedsYou));
        let version = run.solution_version;
        assert!(run.apply(research_accepted(version), 20).is_err());
        turn(&mut run, "research", &research("Two", &[(1, "Yes")]));
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(run.research().unwrap().text, "Two");
    }
    // At work it is told so too, and the user in the end.
    ok(&mut run, sent_back());
    for _ in 0..2 {
        turn(&mut run, "research", &research("Two", &[]));
        is(&run, "research", Working, None);
    }
    turn(&mut run, "research", &research("Two", &[]));
    let why = run.steps["research"].why.clone();
    assert!(
        matches!(&why, Some(Why::Failed { message }) if message.contains("has lost 1")),
        "{why:?}"
    );
    // A new chat has to know them.
    let first = first_message(&run, "research");
    assert!(first.contains("1. Q1?"), "{first}");
}

#[test]
fn a_new_analysis_reaches_the_research_until_it_is_accepted() {
    let mut run = researched();
    let actions = ok(&mut run, Event::AnalysisRedone { at: 20 });
    let told = prompts::analysis_redone(true);
    assert_eq!(actions, [send("research", told)]);
    let mut run = accepted_research();
    assert_eq!(ok(&mut run, Event::AnalysisRedone { at: 20 }), []);
    assert!(run.task_changed && run.is_ready());
    turn(&mut run, "research", &research("Two", &[(1, "")]));
    assert!(run.task_changed);
    ok(&mut run, research_accepted(2));
    assert!(!run.task_changed);
}

#[test]
fn a_task_of_another_kind_gets_no_code() {
    // Tagged once the solution was there.
    let mut run = at_approval();
    run.issue.kind = TaskKind::Analytics;
    assert!(run.is_other_kind());
    refused(&mut run, approved(1));
    // While the rule looks at it.
    let mut run = checking();
    run.issue.kind = TaskKind::Analytics;
    ok(&mut run, accepted(1, 1));
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    assert!(run.places.is_empty());
    let mut run = researched();
    run.issue.kind = TaskKind::Dev;
    refused(&mut run, research_accepted(1));
    // One that is approved goes on.
    let mut run = in_first_code();
    run.issue.kind = TaskKind::Analytics;
    assert!(!run.is_other_kind());
}

/// The block of a solution with one decision, which `reversible` makes clear.
fn choosing(text: &str, reversible: bool) -> String {
    let decision = format!(
        r#"{{"question": "Where?", "options": ["here", "there"], "recommended": 1,
                "reversible": {reversible}, "in_scope": true}}"#
    );
    proposal(text).replace("\"decisions\": []", &format!("\"decisions\": [{decision}]"))
}

/// Handed over in the first turn of the Architect.
fn handed_over() -> Run {
    let mut run = new_run();
    begin(&mut run, "solution");
    ok(&mut run, started("solution"));
    assert_eq!(ok(&mut run, Event::HandOver), []);
    run
}

fn accepted(version: u32, check: u32) -> Event {
    Event::Accepted {
        version,
        check,
        places: vec![place("api")],
    }
}

fn accept(version: u32, check: u32) -> Action {
    Accept { version, check }
}

fn held(run: &Run) -> Option<&Hold> {
    run.factory.as_ref().unwrap().hold.as_ref()
}

fn change(version: u32, decision: u32, option: u32) -> Event {
    Event::ChangeDecision {
        version,
        decision,
        option,
    }
}

/// Handed over, and jirmux checks the first solution.
fn checking() -> Run {
    let mut run = handed_over();
    let actions = ok(&mut run, end("solution", &choosing("One", true)));
    assert_eq!(actions, [accept(1, 1)]);
    run
}

#[test]
fn a_clear_solution_is_accepted_by_rule() {
    let mut run = checking();
    is(&run, "approval", Waiting, None);
    assert_eq!(run.waits_for("approval"), Some(WaitsFor::Rule));
    // Asked once.
    assert_eq!(ok(&mut run, Event::Tick), []);
    refused(&mut run, approved(1));
    assert_eq!(ok(&mut run, accepted(1, 1)), []);
    is(&run, "approval", Done, None);
    assert!(!run.choices[0].by_user);
    assert_eq!(run.places, [place("api")]);
    assert_eq!(run.startable(), ["code"]);
    let first = first_message(&run, "code");
    assert!(first.contains("Decided: Where?: here"), "{first}");
}

#[test]
fn stored_data_holds_a_clear_solution() {
    let mut run = handed_over();
    let text = choosing("A migration drops the visits", true);
    let actions = ok(&mut run, end("solution", &text));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    let words = vec!["migration".to_string()];
    assert_eq!(held(&run), Some(&Hold::StoredData { words }));
    // Later it is still theirs.
    ok(&mut run, sent_back());
    ok(&mut run, end("solution", &choosing("One", true)));
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(run.hold(), None);
}

#[test]
fn a_decision_of_the_user_waits() {
    let mut run = handed_over();
    let actions = ok(&mut run, end("solution", &choosing("One", false)));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(held(&run), Some(&Hold::Decisions));
}

#[test]
fn once_the_users_it_stays_the_users() {
    let mut run = handed_over();
    ok(&mut run, end("solution", &choosing("One", false)));
    ok(&mut run, sent_back());
    let actions = turn(&mut run, "solution", &choosing("Two", true));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    is(&run, "approval", NeedsYou, Some(Why::Approval));
    // Nor after a talk, a second click or a restart.
    turn(&mut run, "solution", &choosing("Three", true));
    let mut run = run.at_rest();
    for event in [Event::Restarted, Event::HandOver, Event::Tick] {
        assert_eq!(ok(&mut run, event), []);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
    }
}

#[test]
fn a_changed_solution_is_not_approved_by_an_old_check() {
    let mut run = checking();
    assert_eq!(turn(&mut run, "solution", &choosing("Two", true)), []);
    assert_eq!(ok(&mut run, accepted(1, 1)), [accept(2, 2)]);
    assert_eq!((&run.approved, &run.places[..]), (&None, &[][..]));
    // Nor does an answer to it count that comes again.
    ignored(&mut run, accepted(1, 1));
    ignored(&mut run, accepted(2, 1));
    ok(&mut run, accepted(2, 2));
    assert_eq!(run.approved.unwrap().text, "Two");

    // What an old check has found is not held against the new one.
    let mut run = checking();
    turn(&mut run, "solution", &choosing("Two", true));
    let not = Event::NotAccepted {
        version: 1,
        check: 1,
        hold: Hold::Questions,
    };
    assert_eq!(ok(&mut run, not), [accept(2, 2)]);
    assert_eq!(held(&run), None);
}

#[test]
fn nothing_is_accepted_while_the_user_talks_to_the_architect() {
    let mut run = checking();
    ok(&mut run, started("solution"));
    assert_eq!(ok(&mut run, accepted(1, 1)), []);
    assert_eq!(run.approved, None);
    let actions = ok(&mut run, end("solution", &choosing("Two", true)));
    assert_eq!(actions, [accept(2, 2)]);
}

#[test]
fn a_solution_the_user_has_discussed_is_theirs() {
    let theirs = |run: &Run, actions: Vec<Action>| {
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(held(run), Some(&Hold::Discussed));
    };
    let same = choosing("One", true);

    // In a paused run, where nothing tells that the Architect has asked.
    let mut run = handed_over();
    ok(&mut run, Event::Pause);
    ok(&mut run, end("solution", &same));
    assert_eq!(turn(&mut run, "solution", QUESTION), []);
    let actions = ok(&mut run, Event::Continue);
    theirs(&run, actions);

    // While jirmux checks: no answer, or the same solution again.
    let mut run = checking();
    let actions = turn(&mut run, "solution", &same);
    theirs(&run, actions);
    let mut run = checking();
    ok(&mut run, started("solution"));
    let actions = ok(&mut run, stopped("solution"));
    theirs(&run, actions);

    // Before the hand-over, by a message or Send back.
    let before = || {
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &same);
        run
    };
    let mut run = before();
    turn(&mut run, "solution", QUESTION);
    let actions = ok(&mut run, Event::HandOver);
    theirs(&run, actions);
    let mut run = before();
    ok(&mut run, sent_back());
    turn(&mut run, "solution", &same);
    let actions = ok(&mut run, Event::HandOver);
    theirs(&run, actions);

    // A remark sent while the solution was written, and answered in the turn
    // that joined that one: both end at once.
    let both = |second: &str| {
        Event::TurnEnded(TurnEnd {
            answers: vec![read_by(&same, &[]), read_by(second, &["the user's"])],
            ..TurnEnd::saying("solution", "")
        })
    };
    for second in [QUESTION, &same] {
        let mut run = handed_over();
        let actions = ok(&mut run, both(second));
        theirs(&run, actions);
    }
    let mut run = handed_over();
    let actions = ok(&mut run, both(&choosing("Two", true)));
    assert_eq!(actions, [accept(1, 1)]);

    // While the Architect works on it anew, and brings the same.
    let mut run = new_run();
    begin(&mut run, "solution");
    turn(&mut run, "solution", &same);
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    turn(&mut run, "solution", QUESTION);
    is(&run, "solution", NeedsYou, Some(Why::Question));
    turn(&mut run, "solution", &same);
    let actions = ok(&mut run, Event::HandOver);
    theirs(&run, actions);

    // Also when the remark joined the turn that a letter of jirmux began.
    for apart in [false, true] {
        let mut run = before();
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        ok(&mut run, started("solution"));
        let letter = run.steps["solution"].live.letters[0].clone();
        let answers = if apart {
            let first = read_by(QUESTION, &[&letter.id]);
            vec![first, read_by(&same, &["the user's"])]
        } else {
            vec![read_by(&same, &[&letter.id, "the user's"])]
        };
        let end = TurnEnd {
            turn: letter.turn,
            answers,
            ..TurnEnd::saying("solution", "")
        };
        ok(&mut run, Event::TurnEnded(end));
        is(&run, "solution", Done, None);
        let actions = ok(&mut run, Event::HandOver);
        theirs(&run, actions);
    }

    // And when the user then stops the pipeline.
    let mut run = before();
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    ok(&mut run, started("solution"));
    let letter = run.steps["solution"].live.letters[0].clone();
    ok(&mut run, Event::Stop);
    stops(&mut run, "solution", letter.turn);
    let end = TurnEnd {
        turn: letter.turn,
        answers: vec![read_by("", &[&letter.id, "the user's"])],
        stopped: true,
        ..TurnEnd::saying("solution", "")
    };
    ok(&mut run, Event::TurnEnded(end));
    ok(&mut run, Event::Continue);
    turn(&mut run, "solution", &same);
    let actions = ok(&mut run, Event::HandOver);
    theirs(&run, actions);

    // While a command of the Architect still runs in the background.
    let mut run = handed_over();
    ok(&mut run, Event::Pause);
    let beside = TurnEnd {
        background: true,
        ..TurnEnd::saying("solution", &same)
    };
    ok(&mut run, Event::TurnEnded(beside));
    turn(&mut run, "solution", QUESTION);
    let actions = ok(&mut run, Event::Continue);
    theirs(&run, actions);

    // Another one is for the rule.
    let mut run = before();
    turn(&mut run, "solution", QUESTION);
    turn(&mut run, "solution", &choosing("Two", true));
    assert_eq!(ok(&mut run, Event::HandOver), [accept(2, 1)]);
}

#[test]
fn an_older_solution_that_was_discussed_is_not_listed_anew() {
    let mut run = at_approval();
    let step = run.steps.get_mut("solution").unwrap();
    if let Some(StepResult::Solution(solution)) = &mut step.result {
        solution.decisions = None;
    }
    turn(&mut run, "solution", QUESTION);
    let actions = ok(&mut run, Event::HandOver);
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    is(&run, "solution", Done, None);
}

#[test]
fn a_choice_of_the_user_stays_theirs_when_it_is_recommended() {
    let mut run = new_run();
    begin(&mut run, "solution");
    turn(&mut run, "solution", &choosing("One", true));
    let event = Event::Approved {
        version: 1,
        places: vec![place("api")],
        picks: vec![Pick {
            decision: 1,
            option: 2,
        }],
    };
    ok(&mut run, event);
    begin_told(&mut run, "code");
    let there = choosing("Two", true).replace("\"recommended\": 1", "\"recommended\": 2");
    turn(&mut run, "solution", &there);
    ok(&mut run, approved(2));
    assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
}

#[test]
fn what_the_check_finds_is_the_users() {
    let mut run = checking();
    let hold = Hold::Worktree {
        repo: Some("api".into()),
        message: "there".into(),
    };
    let not = Event::NotAccepted {
        version: 1,
        check: 1,
        hold: hold.clone(),
    };
    assert_eq!(ok(&mut run, not), [notify(News::Approval, "approval")]);
    assert_eq!(held(&run), Some(&hold));
    let event = Event::Approved {
        version: 1,
        places: vec![place("api")],
        picks: Vec::new(),
    };
    ok(&mut run, event);
    is(&run, "approval", Done, None);
}

#[test]
fn a_task_changed_since_the_hand_over_waits() {
    // Before the first solution.
    let mut run = handed_over();
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    let actions = ok(&mut run, end("solution", &choosing("One", true)));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    assert_eq!(held(&run), Some(&Hold::TaskChanged));

    // While jirmux checks: the solution is of the older text.
    let mut run = checking();
    ok(&mut run, Event::AnalysisRedone { at: 50 });
    assert_eq!(ok(&mut run, accepted(1, 1)), []);
    assert_eq!(run.approved, None);
    let actions = turn(&mut run, "solution", &choosing("Two", true));
    assert_eq!(actions, [notify(News::Approval, "approval")]);
    assert_eq!(held(&run), Some(&Hold::TaskChanged));
}

#[test]
fn a_pause_puts_the_check_off() {
    let mut run = handed_over();
    ok(&mut run, Event::Pause);
    assert_eq!(ok(&mut run, end("solution", &choosing("One", true))), []);
    is(&run, "approval", Waiting, None);
    assert_eq!(run.waits_for("approval"), Some(WaitsFor::Continue));
    assert_eq!(ok(&mut run, Event::Continue), [accept(1, 1)]);
    // In the middle of it too.
    ok(&mut run, Event::Pause);
    assert_eq!(ok(&mut run, accepted(1, 1)), []);
    assert_eq!((&run.approved, held(&run)), (&None, None));
    assert_eq!(ok(&mut run, Event::Continue), [accept(1, 2)]);

    let mut run = run.at_rest();
    assert_eq!(ok(&mut run, Event::Restarted), [accept(1, 3)]);

    let mut run = handed_over();
    run.issue.status_category = "done".into();
    assert_eq!(ok(&mut run, end("solution", &choosing("One", true))), []);
    assert_eq!(run.waits_for("approval"), Some(WaitsFor::TaskDone));
}

#[test]
fn handing_over_twice_is_harmless() {
    let mut run = checking();
    ignored(&mut run, Event::HandOver);
    let mut run = handed_over();
    ignored(&mut run, Event::HandOver);
}

#[test]
fn not_once_approved() {
    refused(&mut in_code(), Event::HandOver);
    let mut run = checking();
    ok(&mut run, accepted(1, 1));
    refused(&mut run, Event::HandOver);
}

#[test]
fn handing_over_continues() {
    // The solution waits for the user, in a paused run.
    let mut run = new_run();
    begin(&mut run, "solution");
    turn(&mut run, "solution", &choosing("One", true));
    ok(&mut run, Event::Pause);
    assert_eq!(ok(&mut run, Event::HandOver), [accept(1, 1)]);
    assert!(!run.paused);
    let handed = run.factory.unwrap();
    assert_eq!((handed.at, handed.analysis_at), (100, 5));

    // Also one that was handed over before.
    let mut run = handed_over();
    ok(&mut run, Event::Stop);
    ok(&mut run, stopped("solution"));
    assert_eq!(run.startable(), [""; 0]);
    ok(&mut run, Event::HandOver);
    assert_eq!(run.startable(), ["solution"]);
}

#[test]
fn the_users_approval_hands_over() {
    let mut run = at_approval();
    ok(&mut run, Event::Pause);
    assert!(!run.counts_for_user());
    ok(&mut run, approved(1));
    let handed = run.factory.clone().unwrap();
    assert_eq!((handed.at, handed.analysis_at), (100, 5));
    assert!(handed.fixes && handed.hold.is_none() && !run.paused);
    assert_eq!(run.startable(), ["code"]);

    // One handed over before there was a loop has it from now on, and what
    // held its solution stays known.
    let mut run = handed_over();
    run.factory.as_mut().unwrap().fixes = false;
    turn(&mut run, "solution", &choosing("One", false));
    ok(&mut run, Event::Pause);
    ok(&mut run, approved(1));
    let handed = run.factory.as_ref().unwrap();
    assert!(handed.fixes && handed.hold.is_some() && run.paused);
}

#[test]
fn an_older_run_is_not_handed_over_by_an_offer() {
    let mut run = in_code();
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, approved(2));
    assert_eq!(run.solution_version, 2);
    assert_eq!((run.offered.is_some(), run.factory), (false, None));
}

#[test]
fn an_older_solution_is_asked_for_its_decisions() {
    let mut run = at_approval();
    let step = run.steps.get_mut("solution").unwrap();
    let Some(StepResult::Solution(solution)) = &mut step.result else {
        unreachable!();
    };
    solution.decisions = None;
    let actions = ok(&mut run, Event::HandOver);
    says(&actions, "solution", &["`decisions`", "`reversible`"]);
    is(&run, "solution", Working, None);
    // The one from before it was asked is not taken.
    let actions = turn(&mut run, "solution", &proposal("One"));
    assert_eq!(actions, [accept(2, 1)]);

    // It says no more than that: the user has to look.
    let mut run = at_approval();
    let step = run.steps.get_mut("solution").unwrap();
    if let Some(StepResult::Solution(solution)) = &mut step.result {
        solution.decisions = None;
    }
    ok(&mut run, Event::HandOver);
    turn(&mut run, "solution", QUESTION);
    is(&run, "solution", NeedsYou, Some(Why::Question));
    // The task has changed since: then all is asked for anew.
    let actions = ok(&mut run, Event::AnalysisRedone { at: 50 });
    assert_eq!(actions, [send("solution", prompts::analysis_redone(false))]);
}

#[test]
fn a_changed_decision_reaches_the_implementer() {
    let mut run = checking();
    refused(&mut run, change(1, 1, 2));
    ok(&mut run, accepted(1, 1));
    begin_told(&mut run, "code");
    for wrong in [
        change(1, 1, 1),
        change(0, 1, 2),
        change(1, 2, 1),
        change(1, 1, 3),
    ] {
        refused(&mut run, wrong);
    }
    let actions = ok(&mut run, change(1, 1, 2));
    says(&actions, "code", &["a decision in it", "Where?: there"]);
    assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
    // Back to what was recommended is the user's too.
    let actions = ok(&mut run, change(1, 1, 1));
    says(&actions, "code", &["Where?: here"]);
    assert!(run.choices[0].by_user);

    turn(&mut run, "code", CODE);
    clean(&mut run, "code");
    assert!(run.is_ready());
    ok(&mut run, change(1, 1, 2));
    assert!(!run.is_ready());
    is(&run, "code", Working, None);

    // First the offer.
    turn(&mut run, "solution", &choosing("Two", true));
    refused(&mut run, change(2, 1, 1));
    ok(&mut run, Event::OfferDropped);
    ok(&mut run, change(2, 1, 1));
}

#[test]
fn the_approval_needs_every_decision() {
    let open = choosing("One", false).replace("\"recommended\": 1,", "");
    let mut run = new_run();
    begin(&mut run, "solution");
    turn(&mut run, "solution", &open);
    refused(&mut run, approved(1));
    let event = |option| Event::Approved {
        version: 1,
        places: vec![place("api")],
        picks: vec![Pick {
            decision: 1,
            option,
        }],
    };
    refused(&mut run, event(3));
    ok(&mut run, event(2));
    assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
}

#[test]
fn leaving_the_board_is_not_the_users_pause() {
    let mut run = handed_over();
    ok(&mut run, Event::LeftBoard);
    assert!(run.paused && run.left_board);
    for event in [Event::Pause, Event::Continue, Event::Stop, Event::HandOver] {
        let mut run = run.clone();
        ok(&mut run, event);
        assert!(!run.left_board);
    }
    ok(&mut run, Event::Pause);
    ok(&mut run, Event::LeftBoard);
    assert!(run.paused && !run.left_board);
}

#[test]
fn a_step_knows_since_when_it_stands_so() {
    let mut run = at_approval();
    assert_eq!(run.steps["approval"].since, Some(100));
    run.apply(Event::Tick, 200).unwrap();
    assert_eq!(run.steps["approval"].since, Some(100));
    run.apply(Event::AnalysisRedone { at: 50 }, 300).unwrap();
    is(&run, "approval", Waiting, None);
    assert_eq!(run.steps["approval"].since, Some(300));
}

#[test]
fn ready_again_is_not_filed() {
    let mut run = in_code();
    refused(&mut run, Event::File);
    ok(&mut run, end("code", CODE));
    clean(&mut run, "code");
    assert_eq!(run.filed, Some(false));
    ok(&mut run, Event::File);
    assert_eq!(run.filed, Some(true));
    turn(&mut run, "code", "Done.");
    clean(&mut run, "code");
    assert!(run.is_ready());
    assert_eq!(run.filed, Some(false));
}

#[test]
fn a_run_of_0_10_0_loads() {
    let mut run = at_approval();
    let mut old = serde_json::to_value(&run).unwrap();
    let fields = old.as_object_mut().unwrap();
    for new in ["factory", "choices", "discussed", "left_board", "filed"] {
        assert!(fields.remove(new).is_some(), "{new}");
    }
    let result = &mut old["steps"]["solution"]["result"];
    assert!(
        result
            .as_object_mut()
            .unwrap()
            .remove("decisions")
            .is_some()
    );
    let mut loaded: Run = serde_json::from_value(old).unwrap();
    assert_eq!((&loaded.factory, loaded.filed), (&None, None));
    // Its open approval still works.
    ok(&mut loaded, Event::Restarted);
    ok(&mut loaded, approved(1));
    is(&loaded, "approval", Done, None);
    ok(&mut run, approved(1));
    assert_eq!(run.choices, []);
}

mod checks;
mod commands;
mod fixing;
mod parts;
