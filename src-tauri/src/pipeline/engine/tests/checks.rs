//! Both checks of the code, and the review above all.

use super::*;
pub(super) use crate::pipeline::findings::tests::{finding, report};
use crate::pipeline::findings::{Finding, Severity, Stand};
use Action::Review;
use PipeState::Found;

pub(super) const REVIEW: &str = "review";

pub(super) fn stop_own(step: &str) -> Action {
    Action::StopOwn { step: of(step) }
}

/// Approved, with the plan made: the Implementer is at work.
pub(super) fn in_code_of_both() -> Run {
    let mut run = run_of(Scheme::without_command());
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    approve_alone(&mut run);
    begin_told(&mut run, "test-plan");
    ok(&mut run, end("test-plan", PLAN));
    begin(&mut run, "code");
    run
}

pub(super) fn began() -> Event {
    Event::ReviewBegan {
        step: of(REVIEW),
        tokens: 1000,
    }
}

/// The number of the review that has begun.
pub(super) fn begin_review(run: &mut Run) -> u32 {
    assert!(run.startable().contains(&of(REVIEW)));
    let actions = ok(run, began());
    let check = check_of(run, REVIEW);
    let step = of(REVIEW);
    assert_eq!(actions, [ReadCommits, Review { step, check }]);
    is(run, REVIEW, Working, None);
    check
}

/// Code is done at `a`; the review and the check of the tests are at work.
pub(super) fn in_both_checks() -> Run {
    let mut run = in_code_of_both();
    turn(&mut run, "code", CODE);
    assert_eq!(clean_at(&mut run, "code", "a"), []);
    assert_eq!(run.startable(), ["test-check", REVIEW]);
    begin_review(&mut run);
    begin_check(&mut run);
    run
}

pub(super) fn begin_check(run: &mut Run) {
    let (step, chat) = (of("test-check"), of("test-check"));
    assert_eq!(ok(run, Event::Began { step, chat }), [ReadCommits]);
}

pub(super) fn outcome(check: u32, outcome: Result<Reviewed, Failure>) -> Event {
    Event::ReviewEnded {
        step: of(REVIEW),
        check,
        outcome,
    }
}

pub(super) fn reviewed(check: u32, commit: &str, found: Vec<Finding>) -> Event {
    let reports = vec![report("api", commit, found)];
    let commits = at(commit);
    outcome(check, Ok(Reviewed { reports, commits }))
}

/// The review that runs ends.
pub(super) fn review(run: &mut Run, commit: &str, found: Vec<Finding>) -> Vec<Action> {
    let check = check_of(run, REVIEW);
    ok(run, reviewed(check, commit, found))
}

pub(super) fn review_fails(run: &mut Run, failure: Failure) -> Vec<Action> {
    let check = check_of(run, REVIEW);
    ok(run, outcome(check, Err(failure)))
}

pub(super) fn major(title: &str) -> Finding {
    finding(Severity::Major, title)
}

pub(super) fn tests_end(run: &mut Run, text: &str, commit: &str) -> Vec<Action> {
    checks(run, text);
    clean_at(run, "test-check", commit)
}

/// Both have found something, which waits for the user.
pub(super) fn both_found() -> Run {
    let mut run = in_both_checks();
    assert_eq!(review(&mut run, "a", vec![major("One"), major("Two")]), []);
    is(&run, REVIEW, Found, None);
    let actions = tests_end(&mut run, MISSING, "a");
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    run
}

/// The tests are well, and only the review has found something.
pub(super) fn review_found(found: Vec<Finding>) -> Run {
    let mut run = in_both_checks();
    tests_end(&mut run, PASSED, "a");
    review(&mut run, "a", found);
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    run
}

pub(super) fn send_findings(step: &str) -> Event {
    Event::SendFindings { step: of(step) }
}

pub(super) fn accept_findings(step: &str) -> Event {
    Event::AcceptFindings { step: of(step) }
}

pub(super) fn answers(all: &str) -> String {
    format!(
        "```jirmux-result\n{{\"repos\": [{{\"repo\": \"api\", \"done\": \"All\"}}], \"answers\": [{all}]}}\n```"
    )
}

pub(super) const FIXED: &str = "{\"finding\": 1, \"answer\": \"fixed\"}";
pub(super) const DISPUTED: &str =
    "{\"finding\": 1, \"answer\": \"disputed\", \"why\": \"It is meant\"}";

/// The Implementer answers and has everything committed at `commit`.
pub(super) fn answer(run: &mut Run, all: &str, commit: &str) -> Vec<Action> {
    turn(run, "code", &answers(all));
    clean_at(run, "code", commit)
}

pub(super) fn stand(run: &Run, id: u32) -> &Stand {
    let mut all = run.book.findings.iter();
    &all.find(|f| f.id == id).unwrap().stand
}

/// The one finding of the review is disputed, and nothing else is left.
pub(super) fn disputed() -> Run {
    let mut run = review_found(vec![major("One")]);
    ok(&mut run, send_findings(REVIEW));
    let actions = answer(&mut run, DISPUTED, "a");
    assert_eq!(actions, [notify(News::NeedsYou, REVIEW)]);
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    run
}

#[test]
fn both_checks_run_after_the_code() {
    let mut run = in_both_checks();
    assert_eq!(tests_end(&mut run, PASSED, "a"), []);
    assert!(!run.is_ready());
    let actions = review(&mut run, "a", vec![]);
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert_eq!(run.steps[REVIEW].tokens, 10);
    assert_eq!(run.book.reviewed, at("a"));
}

#[test]
fn findings_go_in_one_message() {
    for step in [REVIEW, "test-check"] {
        let mut run = both_found();
        assert_eq!(run.findings_to(step), Some("Implementer"));
        let actions = ok(&mut run, send_findings(step));
        says(
            &actions,
            "code",
            &["2. api: Old names stay", "R1 ·", "R2 ·", "`answers`"],
        );
        is(&run, REVIEW, Waiting, None);
        is(&run, "test-check", Waiting, None);
        refused(&mut run, send_findings(step));
    }
}

#[test]
fn a_finding_without_an_answer_is_sent_back() {
    let mut run = both_found();
    ok(&mut run, send_findings(REVIEW));
    says(&turn(&mut run, "code", &answers(FIXED)), "code", &["R2"]);
    let both = format!("{FIXED}, {{\"finding\": 2, \"answer\": \"fixed\"}}");
    answer(&mut run, &both, "b");
    is(&run, "code", Done, None);
    assert_eq!(run.startable(), [REVIEW]);
}

#[test]
fn the_button_waits_for_the_other_check() {
    let mut run = in_both_checks();
    assert_eq!(tests_end(&mut run, MISSING, "a"), []);
    is(&run, "test-check", Found, None);
    assert!(run.findings_to("test-check").is_none());
    refused(&mut run, send_findings("test-check"));
    refused(&mut run, accept_findings("test-check"));
    // Nor while it only waits for a place, or for the end of a limit.
    let limit = Failure::Limit {
        until: Some(200),
        of: None,
    };
    assert_eq!(review_fails(&mut run, limit), []);
    let until = Some(Why::Limit {
        until: 200,
        of: None,
    });
    is(&run, REVIEW, Interrupted, until);
    is(&run, "test-check", Found, None);
    assert_eq!(run.apply(Event::Tick, 200), Ok(vec![]));
    is(&run, REVIEW, Waiting, None);
    is(&run, "test-check", Found, None);
    begin_review(&mut run);
    let actions = review(&mut run, "a", vec![]);
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    is(&run, REVIEW, Done, None);
}

#[test]
fn a_check_begun_again_takes_the_button_back() {
    let mut run = both_found();
    // A question in the chat of Unit QA.
    ok(&mut run, started("test-check"));
    is(&run, REVIEW, Found, None);
    refused(&mut run, send_findings(REVIEW));
    let actions = ok(&mut run, end("test-check", QUESTION));
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
}

#[test]
fn a_late_review_does_not_count() {
    let mut run = in_both_checks();
    let check = check_of(&run, REVIEW);
    // The user writes to the Implementer.
    let actions = ok(&mut run, started("code"));
    assert!(actions.contains(&stop_own(REVIEW)), "{actions:?}");
    is(&run, REVIEW, Waiting, None);
    ignored(&mut run, reviewed(check, "a", vec![major("Old")]));
    ok(&mut run, end("code", CODE));
    clean_at(&mut run, "code", "b");
    let new = begin_review(&mut run);
    assert_ne!(new, check);
    ignored(&mut run, reviewed(check, "a", vec![major("Old")]));
    ignored(&mut run, outcome(check, Err(Failure::Stopped)));
    let stage = |check| Event::OwnStage {
        step: of(REVIEW),
        check,
        repo: of("api"),
        stage: Some(of("verify")),
    };
    ignored(&mut run, stage(check));
    ok(&mut run, stage(new));
    let told = run.steps[REVIEW].live.stage.clone();
    assert_eq!(told, Some((of("api"), Some(of("verify")))));
}

#[test]
fn the_same_commits_keep_their_review() {
    let mut run = in_both_checks();
    review(&mut run, "a", vec![]);
    tests_end(&mut run, PASSED, "a");
    assert!(run.is_ready());
    turn(&mut run, "code", "You are welcome.");
    let actions = clean_at(&mut run, "code", "a");
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    // Others do not.
    turn(&mut run, "code", "Done.");
    clean_at(&mut run, "code", "b");
    is(&run, REVIEW, Waiting, None);
    assert_eq!(run.startable(), [REVIEW]);
}

#[test]
fn a_changed_plan_leaves_the_review() {
    let mut run = in_both_checks();
    review(&mut run, "a", vec![]);
    tests_end(&mut run, PASSED, "a");
    turn(&mut run, "test-plan", OTHER_PLAN);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    is(&run, REVIEW, Done, None);
    is(&run, "test-check", Working, None);
}

#[test]
fn new_commits_drop_what_was_accepted_or_skipped() {
    let mut run = both_found();
    let actions = ok(&mut run, accept_findings(REVIEW));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(run.steps["test-check"].accepted && run.steps[REVIEW].accepted);
    turn(&mut run, "code", "You are welcome.");
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready());
    turn(&mut run, "code", "Done.");
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    assert!(!run.steps[REVIEW].accepted);

    let mut run = in_both_checks();
    tests_end(&mut run, PASSED, "a");
    let actions = review_fails(&mut run, Failure::Missing);
    assert_eq!(actions, [notify(News::NeedsYou, REVIEW)]);
    is(&run, REVIEW, NeedsYou, Some(Why::NoRevmux));
    let skip = Event::SkipCheck { step: of(REVIEW) };
    assert_eq!(ok(&mut run, skip.clone()), [notify(News::Ready, "ready")]);
    assert!(run.steps[REVIEW].skipped);
    refused(&mut run, skip);
    turn(&mut run, "code", "You are welcome.");
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready());
    turn(&mut run, "code", "Done.");
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    assert!(!run.steps[REVIEW].skipped);
}

#[test]
fn only_what_cannot_be_reviewed_is_skipped() {
    let skip = |step: &str| Event::SkipCheck { step: of(step) };
    let mut run = in_both_checks();
    refused(&mut run, skip(REVIEW));
    let mut run = both_found();
    refused(&mut run, skip(REVIEW));
    refused(&mut run, skip("test-check"));
}

#[test]
fn a_dispute_without_a_commit_checks_nothing_again() {
    let mut run = both_found();
    ok(&mut run, send_findings(REVIEW));
    let two = format!("{DISPUTED}, {{\"finding\": 2, \"answer\": \"fixed\"}}");
    let actions = answer(&mut run, &two, "a");
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    assert!(run.startable().is_empty());
    assert!(matches!(stand(&run, 1), Stand::Disputed { .. }));
    // Nothing was committed, so it cannot be fixed.
    assert_eq!(*stand(&run, 2), Stand::Open);
}

#[test]
fn disputes_come_before_ready() {
    let mut run = disputed();
    assert_eq!(run.findings_to(REVIEW), None);
    refused(&mut run, send_findings(REVIEW));
    refused(&mut run, Event::Disputes { fix: vec![7] });
    let actions = ok(&mut run, Event::Disputes { fix: vec![] });
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(matches!(stand(&run, 1), Stand::Agreed { .. }));
    // First what is open is dealt with.
    let mut run = both_found();
    refused(&mut run, Event::Disputes { fix: vec![] });
    refused(&mut in_both_checks(), Event::Disputes { fix: vec![] });
}

#[test]
fn what_must_be_fixed_is_not_disputed_again() {
    let mut run = disputed();
    let actions = ok(&mut run, Event::Disputes { fix: vec![1] });
    says(&actions, "code", &["R1 ·", "the user wants this one fixed"]);
    let actions = turn(&mut run, "code", &answers(DISPUTED));
    says(&actions, "code", &["cannot be disputed again"]);
    answer(&mut run, FIXED, "b");
    begin_review(&mut run);
    review(&mut run, "b", vec![]);
    is(&run, REVIEW, Done, None);
    assert!(run.book.findings.is_empty());
}

#[test]
fn a_new_solution_makes_the_review_whole() {
    let mut run = in_both_checks();
    review(&mut run, "a", vec![]);
    tests_end(&mut run, PASSED, "a");
    assert!(!run.book.whole);
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, approved(2));
    assert!(run.book.whole);
    turn(&mut run, "test-plan", PLAN);
    turn(&mut run, "code", CODE);
    // Though nothing was committed.
    clean_at(&mut run, "code", "a");
    begin_review(&mut run);
    review(&mut run, "a", vec![]);
    assert!(!run.book.whole);
}

#[test]
fn a_new_solution_stops_the_review() {
    let mut run = in_both_checks();
    turn(&mut run, "solution", &proposal("Two"));
    let actions = ok(&mut run, approved(2));
    assert!(actions.contains(&stop_own(REVIEW)), "{actions:?}");
    is(&run, REVIEW, Waiting, None);
    assert!(!run.startable().contains(&of(REVIEW)));
}

#[test]
fn a_failure_is_tried_once_more_and_then_told() {
    let mut run = in_both_checks();
    let broken = || Failure::Other("it broke".into());
    assert_eq!(review_fails(&mut run, broken()), []);
    is(&run, REVIEW, Waiting, None);
    begin_review(&mut run);
    let actions = review_fails(&mut run, broken());
    assert_eq!(actions, [notify(News::NeedsYou, REVIEW)]);
    is(&run, REVIEW, NeedsYou, failed("it broke"));
    // It is over for the check of the tests.
    let actions = tests_end(&mut run, MISSING, "a");
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    ok(&mut run, retry(REVIEW));
    is(&run, "test-check", Found, None);
    // Counted anew.
    begin_review(&mut run);
    review_fails(&mut run, broken());
    is(&run, REVIEW, Waiting, None);
    // New code too.
    begin_review(&mut run);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", CODE));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    review_fails(&mut run, broken());
    is(&run, REVIEW, Waiting, None);
}

#[test]
fn a_pause_lets_the_review_end() {
    let mut run = in_both_checks();
    tests_end(&mut run, PASSED, "a");
    assert_eq!(ok(&mut run, Event::Pause), []);
    review(&mut run, "a", vec![major("One")]);
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    // None begins.
    let mut run = in_code_of_both();
    turn(&mut run, "code", CODE);
    ok(&mut run, Event::Pause);
    clean_at(&mut run, "code", "a");
    assert!(run.startable().is_empty());
    assert!(run.apply(began(), 100).is_err());
    ok(&mut run, Event::Continue);
    begin_review(&mut run);
}

#[test]
fn a_stop_ends_the_review_and_continue_begins_it_again() {
    let mut run = in_both_checks();
    tests_end(&mut run, PASSED, "a");
    let check = check_of(&run, REVIEW);
    assert_eq!(ok(&mut run, Event::Stop), [stop_own(REVIEW)]);
    is(&run, REVIEW, Interrupted, Some(Why::Stopped));
    ignored(&mut run, outcome(check, Err(Failure::Stopped)));
    ok(&mut run, Event::Continue);
    begin_review(&mut run);
}

#[test]
fn a_restart_begins_the_review_again_once() {
    let mut run = in_both_checks();
    tests_end(&mut run, PASSED, "a");
    let restart = |run: &mut Run| {
        *run = run.clone().at_rest();
        ok(run, Event::Restarted)
    };
    restart(&mut run);
    is(&run, REVIEW, Waiting, None);
    begin_review(&mut run);
    restart(&mut run);
    is(&run, REVIEW, Interrupted, Some(Why::Restarted));
    ok(&mut run, Event::Continue);
    begin_review(&mut run);
    restart(&mut run);
    is(&run, REVIEW, Waiting, None);
    // Other commits, another count.
    begin_review(&mut run);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", CODE));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    restart(&mut run);
    is(&run, REVIEW, Waiting, None);

    let mut run = in_both_checks();
    ok(&mut run, Event::Pause);
    restart(&mut run);
    is(&run, REVIEW, Interrupted, Some(Why::Restarted));
}

#[test]
fn a_restart_keeps_what_was_found_and_answered() {
    let mut run = disputed();
    let json = serde_json::to_string(&run).unwrap();
    let mut loaded: Run = serde_json::from_str(&json).unwrap();
    ok(&mut loaded, Event::Restarted);
    assert_eq!(loaded.book, run.book);
    is(&loaded, REVIEW, NeedsYou, Some(Why::Findings));
    // One that has found something waits for the other as before.
    run = in_both_checks();
    review(&mut run, "a", vec![major("One")]);
    ok(&mut run, Event::Restarted);
    is(&run, REVIEW, Found, None);
    is(&run, "test-check", Interrupted, Some(Why::Restarted));
}

#[test]
fn commits_the_other_check_was_not_made_on_have_it_made_anew() {
    // Made by hand after the check of the tests, before the review began.
    let mut run = in_code_of_both();
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    begin_check(&mut run);
    tests_end(&mut run, PASSED, "a");
    is(&run, "test-check", Done, None);
    begin_review(&mut run);
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    says(&actions[1..], "test-check", &["no longer counts"]);
    is(&run, "test-check", Working, None);
    // And the other way round.
    let mut run = in_both_checks();
    review(&mut run, "a", vec![]);
    ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    is(&run, REVIEW, Waiting, None);
    assert_eq!(run.startable(), [REVIEW]);
}

#[test]
fn findings_that_were_read_reach_a_new_chat() {
    let mut run = review_found(vec![major("One")]);
    ok(&mut run, send_findings(REVIEW));
    turn(&mut run, "code", QUESTION);
    let chat = of("code");
    ok(&mut run, Event::ChatGone { chat });
    ok(&mut run, retry("code"));
    begin(&mut run, "code");
    let first = first_message(&run, "code");
    assert_eq!(first.matches("R1 ·").count(), 1, "{first}");
}

#[test]
fn minor_ones_are_the_users_too() {
    let mut run = review_found(vec![finding(Severity::Minor, "Small")]);
    says(&ok(&mut run, send_findings(REVIEW)), "code", &["R1 ·"]);
}

#[test]
fn checks_one_after_the_other_do_not_wait_for_each_other() {
    let mut scheme = Scheme::without_command();
    for step in &mut scheme.steps {
        match step.id.as_str() {
            "review" => step.after = vec![of("test-check")],
            "ready" => step.after = vec![of("review")],
            _ => {}
        }
    }
    let mut run = in_code_of_both();
    run.scheme = scheme;
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    begin_check(&mut run);
    let actions = tests_end(&mut run, MISSING, "a");
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
}

#[test]
fn a_run_of_part_1_loads_and_goes_on() {
    let load = |text: &str| -> Run { serde_json::from_str(text).unwrap() };
    let mut run = load(include_str!("../../../../test-data/run-part1-code.json"));
    ok(&mut run, Event::Restarted);
    is(&run, "code", Interrupted, Some(Why::Restarted));
    ok(&mut run, Event::Continue);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "b");
    // It keeps its scheme, which has no review.
    begin_check(&mut run);
    tests_end(&mut run, PASSED, "b");
    assert!(run.is_ready() && run.book == Book::default());

    let mut run = load(include_str!("../../../../test-data/run-part1-ready.json"));
    let before = run.clone();
    ok(&mut run, Event::Restarted);
    assert!(run == before && run.is_ready());
}

#[test]
fn check_again_checks_both_anew() {
    let mut run = in_both_checks();
    refused(&mut run, Event::CheckAgain);
    tests_end(&mut run, PASSED, "a");
    review(&mut run, "a", vec![]);
    assert!(run.is_ready());
    // Nothing has come.
    assert_eq!(ok(&mut run, Event::CheckAgain), [ReadCommits]);
    ok(&mut run, Event::Commits(at("a"), Ok(Vec::new())));
    assert!(run.is_ready());
    ok(&mut run, Event::CheckAgain);
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    assert!(matches!(&actions[..], [ReadCommits, Send { chat, .. }] if chat == "test-check"));
    is(&run, REVIEW, Waiting, None);
    begin_review(&mut run);
    assert!(!run.is_ready());
    review(&mut run, "b", vec![]);
    tests_end(&mut run, PASSED, "b");
    assert!(run.is_ready());
}

#[test]
fn it_is_known_when_disputes_can_be_settled() {
    let mut run = review_found(vec![major("One"), major("Two")]);
    assert!(!run.can_settle());
    ok(&mut run, send_findings(REVIEW));
    let both = format!("{DISPUTED}, {{\"finding\": 2, \"answer\": \"disputed\", \"why\": \"So\"}}");
    answer(&mut run, &both, "a");
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    assert!(run.can_settle());
    // One that is open is decided about first.
    ok(&mut run, Event::Disputes { fix: vec![1] });
    answer(&mut run, FIXED, "a");
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    assert!(!run.can_settle());
}

#[test]
fn commits_the_review_has_seen_first_do_not_count_for_the_tests() {
    let mut run = in_both_checks();
    checks(&mut run, PASSED);
    let actions = review(&mut run, "b", vec![]);
    says(&actions[1..], "test-check", &["Check every point anew"]);
}

#[test]
fn a_review_that_is_skipped_leaves_what_is_open() {
    let mut run = review_found(vec![major("One"), finding(Severity::Minor, "Small")]);
    // Something else is committed.
    turn(&mut run, "code", "Done.");
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    tests_end(&mut run, PASSED, "b");
    review_fails(&mut run, Failure::Missing);
    let step = of(REVIEW);
    ok(&mut run, Event::SkipCheck { step });
    is(&run, REVIEW, NeedsYou, Some(Why::Findings));
    ok(&mut run, accept_findings(REVIEW));
    assert!(run.is_ready());
}

#[test]
fn a_review_that_begins_does_not_hide_new_commits_from_the_tests() {
    // In its first turn, and in one that checks anew.
    let mut first = in_both_checks();
    ok(&mut first, Event::Commits(at("a"), Ok(Vec::new())));
    let mut again = in_both_checks();
    tests_end(&mut again, PASSED, "a");
    review(&mut again, "a", vec![]);
    turn(&mut again, "code", "Done.");
    clean_at(&mut again, "code", "a2");
    is(&again, "test-check", Working, None);
    ok(&mut again, Event::Commits(at("a2"), Ok(Vec::new())));
    begin_review(&mut again);
    for mut run in [first, again] {
        // The review has begun again.
        ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
        review(&mut run, "b", vec![]);
        tests_end(&mut run, PASSED, "b");
        assert!(!run.is_ready());
        let s = &run.steps["test-check"];
        assert!(matches!(s.why, Some(Why::Failed { .. })), "{:?}", s.why);
        // Tried again it looks at those.
        let step = of("test-check");
        ok(&mut run, Event::Retry { step });
        ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
        tests_end(&mut run, PASSED, "b");
        assert!(run.is_ready());
    }
}

#[test]
fn a_restart_does_not_hide_new_commits_from_the_tests() {
    let mut run = in_both_checks();
    ok(&mut run, Event::Commits(at("a"), Ok(Vec::new())));
    ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    review(&mut run, "b", vec![]);
    ok(&mut run, end("test-check", QUESTION));
    let saved = serde_json::to_string(&run).unwrap();
    let mut run: Run = serde_json::from_str(&saved).unwrap();
    ok(&mut run, Event::Restarted);
    ok(&mut run, started("test-check"));
    ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    tests_end(&mut run, PASSED, "b");
    assert!(!run.is_ready());
    let s = &run.steps["test-check"];
    assert!(matches!(s.why, Some(Why::Failed { .. })), "{:?}", s.why);
}
