//! Manual QA: the plan for the stand, and its comparison with the code.

use super::checks::*;
use super::*;
use crate::pipeline::findings::Stand;
use crate::pipeline::fixing::LoopHold;
use PipeState::Found;

const PLAN_STEP: &str = "stand-plan";
const CHECK: &str = "stand-check";

const STAND_PLAN: &str = "```jirmux-result\n{\"points\": [{\"id\": 1, \"check\": \"Empty is refused\", \"expected\": \"400\"}, {\"id\": 2, \"check\": \"Old keys stay\", \"expected\": \"All are listed\"}]}\n```";
const LATER_PLAN: &str = "```jirmux-result\n{\"points\": [{\"id\": 2, \"check\": \"Old keys stay\", \"expected\": \"All are listed\"}]}\n```";
const NO_POINTS: &str = "```jirmux-result\n{\"text\": \"Only a comment changes\"}\n```";

fn point(id: u32, verdict: &str, expected: &str) -> String {
    format!(
        "{{\"id\": {id}, \"check\": \"Point {id}\", \"steps\": [\"Send it\"], \"expected\": \"{expected}\", \
         \"verdict\": \"{verdict}\", \"note\": \"It gives 500\", \"repo\": \"api\", \"file\": \"a.go\", \"line\": 3}}"
    )
}

fn compared(points: &[String]) -> String {
    let points = points.join(", ");
    format!("```jirmux-result\n{{\"points\": [{points}]}}\n```")
}

fn fits() -> String {
    compared(&[
        point(1, "changed", "422"),
        point(2, "holds", "All are listed"),
    ])
}

fn differs() -> String {
    compared(&[
        point(1, "differs", "400"),
        point(2, "holds", "All are listed"),
    ])
}

/// Approved and handed over, with only the review beside it; code is at work.
fn planning() -> Run {
    let scheme = Scheme::default_scheme().strip_tests();
    let mut run = run_of(scheme.less(|id| id == "lint"));
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    approve_alone(&mut run);
    run.factory = Some(HandOver {
        at: 1,
        analysis_at: 5,
        hold: None,
        fixes: true,
    });
    begin(&mut run, PLAN_STEP);
    begin(&mut run, "code");
    run
}

fn begin_compare(run: &mut Run) {
    let (step, chat) = (of(CHECK), of(CHECK));
    assert_eq!(ok(run, Event::Began { step, chat }), [ReadCommits]);
}

/// Code is done at `a`, and both checks are at work.
fn comparing() -> Run {
    let mut run = planning();
    turn(&mut run, PLAN_STEP, STAND_PLAN);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    assert_eq!(run.startable(), [REVIEW, CHECK]);
    begin_review(&mut run);
    begin_compare(&mut run);
    run
}

fn compare(run: &mut Run, text: &str, commit: &str) -> Vec<Action> {
    let actions = ok(run, end(CHECK, text));
    let check = check_of(run, CHECK);
    let step = of(CHECK);
    assert_eq!(actions, [CheckClean { step, check }]);
    clean_at(run, CHECK, commit)
}

/// The Implementer was sent the first point, and works.
fn sent() -> Run {
    let mut run = comparing();
    review(&mut run, "a", vec![]);
    let actions = compare(&mut run, &differs(), "a");
    says(&actions, "code", &["contradicts", "R1 ·", "400", "500"]);
    run
}

fn skip(step: &str) -> Event {
    Event::SkipCheck { step: of(step) }
}

#[test]
fn a_plan_that_fits_is_ready() {
    let mut run = comparing();
    let text = first_message(&run, CHECK);
    for part in ["Old keys stay", "from abc", "not as in", "1. Empty"] {
        assert_eq!(text.contains(part), part != "not as in", "{part}: {text}");
    }
    review(&mut run, "a", vec![]);
    let actions = compare(&mut run, &fits(), "a");
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    let Some(StepResult::StandCheck(check)) = &run.steps[CHECK].result else {
        panic!("no result");
    };
    assert_eq!((&*check.points[0].was, &*check.points[1].was), ("400", ""));
    assert!(run.book.findings.is_empty());
}

#[test]
fn the_one_who_writes_does_not_know_the_plan() {
    let mut run = planning();
    assert_eq!(turn(&mut run, PLAN_STEP, STAND_PLAN), []);
    assert!(!first_message(&run, "code").contains("Empty is refused"));
    assert!(run.steps["code"].owed.iter().all(|o| *o == Owed::Task));
}

#[test]
fn what_differs_goes_back_with_the_review() {
    let mut run = comparing();
    assert_eq!(compare(&mut run, &differs(), "a"), []);
    is(&run, CHECK, Found, None);
    let actions = review(&mut run, "a", vec![major("It breaks")]);
    let parts = ["reviewed", "R2 ·", "contradicts", "R1 ·", "`answers`"];
    says(&actions, "code", &parts);
    assert_eq!(run.fixing.rounds, 1);
    is(&run, CHECK, Waiting, None);
}

#[test]
fn it_is_compared_again_in_the_same_chat() {
    let mut run = sent();
    ok(&mut run, end("code", &answers(FIXED)));
    let actions = clean_at(&mut run, "code", "b");
    assert_eq!(actions[0], ReadCommits);
    let parts = [
        "no longer counts",
        "Old keys stay",
        "R1 ·",
        "says that it is fixed",
    ];
    says(&actions[1..], CHECK, &parts);
    // Only what is new since the last time.
    says(&actions[1..], CHECK, &["last looked", "diff a HEAD"]);
    begin_review(&mut run);
    review(&mut run, "b", vec![]);
    let actions = compare(&mut run, &fits(), "b");
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(run.book.findings.is_empty());
}

#[test]
fn the_same_point_is_the_same_finding() {
    let mut run = sent();
    ok(&mut run, end("code", &answers(FIXED)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    review(&mut run, "b", vec![]);
    let actions = compare(&mut run, &differs(), "b");
    assert_eq!(actions, [notify(News::NeedsYou, CHECK)]);
    let hold = LoopHold::NoProgress;
    is(&run, CHECK, NeedsYou, Some(Why::Loop { hold }));
    assert_eq!((run.book.findings.len(), run.book.last_id), (1, 1));
}

#[test]
fn a_dispute_is_the_users() {
    let mut run = sent();
    ok(&mut run, end("code", &answers(DISPUTED)));
    let actions = clean_at(&mut run, "code", "a");
    // On the same commits nobody is asked again.
    assert_eq!(actions, [notify(News::NeedsYou, CHECK)]);
    is(&run, CHECK, NeedsYou, Some(Why::Stand));
    is(&run, REVIEW, Done, None);
    assert!(run.can_settle_at(CHECK) && !run.can_settle_at(REVIEW));
    let mut fixed = run.clone();
    let actions = ok(&mut run, Event::Disputes { fix: vec![] });
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(matches!(stand(&run, 1), Stand::Agreed { .. }));
    let actions = ok(&mut fixed, Event::Disputes { fix: vec![1] });
    says(&actions, "code", &["R1 ·", "the user wants this one fixed"]);
}

#[test]
fn disputes_of_both_are_settled_at_once() {
    let mut run = comparing();
    review(&mut run, "a", vec![major("It breaks")]);
    compare(&mut run, &differs(), "a");
    let both = format!("{DISPUTED}, {}", DISPUTED.replace(": 1,", ": 2,"));
    ok(&mut run, end("code", &answers(&both)));
    clean_at(&mut run, "code", "a");
    assert!(run.can_settle_at(CHECK) && run.can_settle_at(REVIEW));
    let actions = ok(&mut run, Event::Disputes { fix: vec![] });
    assert_eq!(actions, [notify(News::Ready, "ready")]);
}

#[test]
fn a_check_leaves_the_findings_of_the_other() {
    let mut run = comparing();
    review(&mut run, "a", vec![major("It breaks")]);
    compare(&mut run, &differs(), "a");
    let both = format!("{FIXED}, {}", FIXED.replace(": 1,", ": 2,"));
    ok(&mut run, end("code", &answers(&both)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    // Neither opens again what the other has to look at.
    review(&mut run, "b", vec![]);
    let left: Vec<_> = run.book.findings.iter().map(|f| f.point).collect();
    assert_eq!(left, [Some(1)]);
    assert_eq!(stand(&run, 2), &Stand::Fixed);
}

#[test]
fn a_bad_verdict_is_sent_back() {
    let mut run = comparing();
    let one = compared(&[point(1, "holds", "400")]);
    let actions = ok(&mut run, end(CHECK, &one));
    says(&actions, CHECK, &["nothing about 2"]);
    let mut stray = point(2, "differs", "All");
    stray = stray.replace("\"api\"", "\"web\"");
    let stray = compared(&[point(1, "holds", "400"), stray]);
    says(&ok(&mut run, end(CHECK, &stray)), CHECK, &["`web`"]);
}

#[test]
fn commits_that_come_while_it_compares_do_not_count() {
    let mut run = comparing();
    let actions = ok(&mut run, Event::Commits(at("a"), Ok(Vec::new())));
    assert_eq!(actions, []);
    let actions = compare(&mut run, &fits(), "b");
    assert_eq!(actions, [notify(News::NeedsYou, CHECK)]);
    let failed = matches!(run.steps[CHECK].why, Some(Why::Failed { .. }));
    assert!(failed && run.steps[CHECK].result.is_none());
}

#[test]
fn a_plan_without_points_needs_no_comparison() {
    let mut run = planning();
    turn(&mut run, PLAN_STEP, NO_POINTS);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    is(&run, CHECK, Done, None);
    begin_review(&mut run);
    let actions = review(&mut run, "a", vec![]);
    assert_eq!(actions, [notify(News::Ready, "ready")]);
}

#[test]
fn code_does_not_wait_for_a_plan_left_out() {
    let mut run = planning();
    refused(&mut run, skip(PLAN_STEP));
    ok(&mut run, end(PLAN_STEP, QUESTION));
    assert!(run.can_skip(PLAN_STEP) && !run.can_skip("code"));
    ok(&mut run, skip(PLAN_STEP));
    is(&run, PLAN_STEP, Done, None);
    assert!(run.steps[PLAN_STEP].skipped);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    is(&run, CHECK, Done, None);
    // An answer in its chat brings one after all.
    turn(&mut run, PLAN_STEP, STAND_PLAN);
    assert!(!run.steps[PLAN_STEP].skipped);
    assert!(run.startable().contains(&of(CHECK)));
}

#[test]
fn a_comparison_is_left_out() {
    let mut run = comparing();
    review(&mut run, "a", vec![]);
    refused(&mut run, skip(CHECK));
    ok(&mut run, Event::ChatGone { chat: of(CHECK) });
    let actions = ok(&mut run, skip(CHECK));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert!(run.steps[CHECK].skipped && run.steps[CHECK].chat.is_none());
    // It holds for the same commits.
    turn(&mut run, "code", "You are welcome.");
    clean_at(&mut run, "code", "a");
    assert!(run.is_ready());
    // Others need one again, in a new chat.
    turn(&mut run, "code", "Done.");
    clean_at(&mut run, "code", "b");
    begin_compare(&mut run);
    assert!(!run.steps[CHECK].skipped);
}

#[test]
fn what_was_found_cannot_be_left_out() {
    let mut run = comparing();
    run.factory = None;
    review(&mut run, "a", vec![]);
    compare(&mut run, &differs(), "a");
    is(&run, CHECK, NeedsYou, Some(Why::Stand));
    refused(&mut run, skip(CHECK));
    assert_eq!(run.findings_to(CHECK), Some("Implementer"));
    let actions = ok(&mut run, accept_findings(CHECK));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
}

#[test]
fn another_plan_or_solution_drops_what_was_found() {
    let mut run = comparing();
    run.factory = None;
    review(&mut run, "a", vec![]);
    compare(&mut run, &differs(), "a");
    let mut same = run.clone();
    turn(&mut same, PLAN_STEP, STAND_PLAN);
    assert_eq!(same.book.findings.len(), 1);
    let mut later = run.clone();
    turn(&mut later, PLAN_STEP, LATER_PLAN);
    assert!(later.book.findings.is_empty());
    is(&later, CHECK, Working, None);

    turn(&mut run, "solution", &proposal("Two"));
    let version = run.solution_version;
    let actions = ok(&mut run, approved(version));
    let told = |to: &str| {
        let mut all = actions.iter();
        all.any(|a| matches!(a, Send { chat, .. } if chat == to))
    };
    assert!(
        told(PLAN_STEP) && told("code") && !told(CHECK),
        "{actions:?}"
    );
    assert!(run.book.findings.is_empty() && run.steps[CHECK].result.is_none());
    // Of another solution nothing was compared yet.
    assert!(run.steps[CHECK].compared.is_empty());
    is(&run, CHECK, Waiting, None);
}

#[test]
fn a_question_about_it_changes_nothing() {
    let mut run = comparing();
    review(&mut run, "a", vec![]);
    compare(&mut run, &fits(), "a");
    let actions = ok(&mut run, started(CHECK));
    assert_eq!(actions, [ReadCommits]);
    let actions = ok(&mut run, end(CHECK, "Because."));
    assert_eq!(actions, [notify(News::Ready, "ready")]);
}

#[test]
fn after_a_restart_it_goes_on_by_itself() {
    let mut run = comparing();
    ok(&mut run, end(CHECK, QUESTION));
    ok(&mut run, started(CHECK));
    let json = serde_json::to_string(&run).unwrap();
    let mut loaded: Run = serde_json::from_str(&json).unwrap();
    let actions = ok(&mut loaded, Event::Restarted);
    is(&loaded, CHECK, Working, None);
    let told = |a: &Action| matches!(a, Send { chat, .. } if chat == CHECK);
    assert!(actions.iter().any(told), "{actions:?}");
}
