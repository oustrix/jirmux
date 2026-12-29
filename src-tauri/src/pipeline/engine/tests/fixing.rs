//! The loop of a task that was handed over.

use super::checks::*;
use super::*;
use crate::pipeline::findings::{Finding, Severity};
use crate::pipeline::fixing::LoopHold;
use PipeState::Found;

/// The user has handed it over, and approved the solution themselves.
fn hand(run: &mut Run) {
    run.factory = Some(HandOver {
        at: 1,
        analysis_at: 5,
        hold: Some(Hold::Decisions),
        fixes: true,
    });
}

/// Both checks are at work.
fn looping() -> Run {
    let mut run = in_both_checks();
    hand(&mut run);
    run
}

fn in_file(file: &str) -> Finding {
    Finding {
        file: file.into(),
        ..major("It breaks")
    }
}

/// The answers to the findings that wait for one.
fn all_fixed(run: &Run) -> String {
    let sent = run.book.findings.iter();
    let sent = sent.filter(|f| f.stand == crate::pipeline::findings::Stand::Sent);
    let fixed = sent.map(|f| format!("{{\"finding\": {}, \"answer\": \"fixed\"}}", f.id));
    fixed.collect::<Vec<_>>().join(", ")
}

/// The Implementer has fixed all, in the commit `commit`, and both checks begin.
/// What the end of the code leads to.
fn fix(run: &mut Run, commit: &str) {
    ok(run, started("code"));
    let fixed = all_fixed(run);
    ok(run, end("code", &answers(&fixed)));
    clean_at(run, "code", commit);
    is(run, "test-check", Working, None);
    begin_review(run);
}

/// Both checks end, the tests well.
fn found(run: &mut Run, commit: &str, found: Vec<Finding>) -> Vec<Action> {
    tests_end(run, PASSED, commit);
    review(run, commit, found)
}

fn why_loop(hold: LoopHold) -> Option<Why> {
    Some(Why::Loop { hold })
}

fn news(actions: &[Action]) -> usize {
    let news = actions.iter();
    news.filter(|a| matches!(a, Action::Notify { .. })).count()
}

fn loop_on() -> Event {
    Event::LoopOn { tokens: 100 }
}

/// Three rounds were not enough.
fn used_up() -> Run {
    let mut run = looping();
    for (n, commit) in ["a", "b", "c"].into_iter().enumerate() {
        let left = in_file(&format!("{commit}.go"));
        let actions = found(&mut run, commit, vec![left]);
        says(&actions, "code", &[&format!("R{} ·", n + 1)]);
        assert_eq!(run.fixing.rounds, n as u32 + 1);
        is(&run, "code", Working, None);
        fix(&mut run, ["b", "c", "d"][n]);
    }
    run
}

#[test]
fn three_rounds_then_the_user() {
    let mut run = used_up();
    let actions = found(&mut run, "d", vec![in_file("d.go"), in_file("e.go")]);
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, why_loop(LoopHold::Rounds));
    is(&run, "test-check", Done, None);
    assert_eq!(run.steps["review"].check, 4);
}

#[test]
fn a_clean_round_is_ready_without_a_click() {
    let mut run = looping();
    // Unit QA's go along, and minor ones in the first round.
    assert_eq!(tests_end(&mut run, MISSING, "a"), []);
    let minor = finding(Severity::Minor, "Small");
    let actions = review(&mut run, "a", vec![minor.clone()]);
    says(&actions, "code", &["2. api: Old names stay", "R1 ·"]);
    fix(&mut run, "b");
    // Later a minor one alone is not worth a round.
    let actions = found(&mut run, "b", vec![minor]);
    assert_eq!(actions, [notify(News::Ready, "ready")]);
    assert_eq!((run.fixing.rounds, run.book.open().count()), (1, 1));
}

#[test]
fn once_the_users_the_loop_waits() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    says(&ok(&mut run, send_findings("review")), "code", &["R4 ·"]);
    fix(&mut run, "e");
    let actions = found(&mut run, "e", vec![in_file("e.go")]);
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    // The reason was dealt with.
    is(&run, "review", NeedsYou, Some(Why::Findings));
    ok(&mut run, accept_findings("review"));
    assert!(run.is_ready());
}

#[test]
fn loop_on_starts_from_zero() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    let actions = ok(&mut run, loop_on());
    says(&actions, "code", &["R4 ·"]);
    assert_eq!((run.fixing.rounds, run.fixing.hold), (1, None));
    refused(&mut run, loop_on());
    fix(&mut run, "e");
    let actions = found(&mut run, "e", vec![in_file("e.go")]);
    says(&actions, "code", &["R5 ·"]);
}

#[test]
fn the_reason_outlives_a_question() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    ok(&mut run, started("test-check"));
    is(&run, "review", Found, None);
    ok(&mut run, end("test-check", QUESTION));
    is(&run, "review", NeedsYou, why_loop(LoopHold::Rounds));
}

#[test]
fn a_pause_holds_the_findings() {
    let mut run = looping();
    tests_end(&mut run, PASSED, "a");
    ok(&mut run, Event::Pause);
    assert_eq!(review(&mut run, "a", vec![major("One")]), []);
    is(&run, "review", Found, None);
    assert_eq!(run.fixing.rounds, 0);
    says(&ok(&mut run, Event::Continue), "code", &["R1 ·"]);
}

#[test]
fn a_limit_takes_no_second_round() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    ok(&mut run, fail("code", "limit", Some(200)));
    let actions = run.apply(Event::Tick, 200).unwrap();
    says(&actions, "code", &[]);
    assert_eq!(run.fixing.rounds, 1);
}

#[test]
fn a_restart_keeps_the_rounds() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    let json = serde_json::to_string(&run).unwrap();
    let mut run: Run = serde_json::from_str(&json).unwrap();
    ok(&mut run, Event::Restarted);
    ok(&mut run, Event::Continue);
    assert_eq!(run.fixing.rounds, 1);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", &answers(FIXED)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    says(
        &found(&mut run, "b", vec![in_file("b.go")]),
        "code",
        &["R2 ·"],
    );
    assert_eq!(run.fixing.rounds, 2);
}

#[test]
fn a_message_of_the_user_takes_no_round() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    fix(&mut run, "b");
    found(&mut run, "b", vec![]);
    assert!(run.is_ready());
    ok(&mut run, started("code"));
    ok(&mut run, end("code", CODE));
    clean_at(&mut run, "code", "c");
    begin_review(&mut run);
    assert_eq!(run.fixing.rounds, 1);
    assert_eq!(found(&mut run, "c", vec![]), [notify(News::Ready, "ready")]);
}

#[test]
fn nothing_committed_calls_the_user() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", &answers(FIXED)));
    let actions = clean_at(&mut run, "code", "a");
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, why_loop(LoopHold::NoCommit));
}

#[test]
fn the_same_test_still_missing_is_no_progress() {
    let mut run = looping();
    tests_end(&mut run, MISSING, "a");
    review(&mut run, "a", vec![]);
    fix(&mut run, "b");
    review(&mut run, "b", vec![]);
    let actions = tests_end(&mut run, MISSING, "b");
    assert_eq!(actions, [notify(News::NeedsYou, "test-check")]);
    is(&run, "test-check", NeedsYou, why_loop(LoopHold::NoProgress));
}

#[test]
fn a_changed_task_stops_the_loop() {
    let mut run = looping();
    ok(&mut run, Event::AnalysisRedone { at: 9 });
    let actions = found(&mut run, "a", vec![major("One")]);
    assert_eq!(news(&actions), 1);
    is(&run, "review", NeedsYou, why_loop(LoopHold::TaskChanged));
    // Known now, until the next one.
    says(&ok(&mut run, loop_on()), "code", &["R1 ·"]);
    fix(&mut run, "b");
    says(
        &found(&mut run, "b", vec![in_file("b.go")]),
        "code",
        &["R2 ·"],
    );
    fix(&mut run, "c");
    ok(&mut run, Event::AnalysisRedone { at: 12 });
    found(&mut run, "c", vec![in_file("c.go")]);
    is(&run, "review", NeedsYou, why_loop(LoopHold::TaskChanged));
}

#[test]
fn the_tokens_are_looked_at_before_a_review() {
    let mut run = looping();
    // The first review has used ten of the ten allowed.
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", &answers(FIXED)));
    clean_at(&mut run, "code", "b");
    let began = Event::ReviewBegan {
        step: of("review"),
        tokens: 10,
    };
    let actions = ok(&mut run, began.clone());
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, Some(Why::NoTokens));
    refused(&mut run, send_findings("review"));
    let mut skipped = run.clone();
    // Reviewed all the same, with the rounds that are left.
    ok(&mut run, Event::LoopOn { tokens: 10 });
    is(&run, "review", Waiting, None);
    assert_eq!((run.fixing.rounds, run.fixing.allowed), (1, 20));
    let actions = ok(&mut run, began);
    assert!(matches!(actions[1], Action::Review { .. }), "{actions:?}");

    let step = of("review");
    ok(&mut skipped, Event::SkipReview { step });
    tests_end(&mut skipped, PASSED, "b");
    assert!(skipped.is_ready());
}

#[test]
fn only_the_loop_is_limited() {
    let mut run = review_found(vec![major("One")]);
    ok(&mut run, send_findings("review"));
    answer(&mut run, FIXED, "b");
    let step = of("review");
    let actions = ok(&mut run, Event::ReviewBegan { step, tokens: 1 });
    assert!(matches!(actions[1], Action::Review { .. }), "{actions:?}");
}

#[test]
fn an_older_hand_over_has_no_loop() {
    let mut run = looping();
    let mut json = serde_json::to_value(&run).unwrap();
    let handed = json["factory"].as_object_mut().unwrap();
    assert!(handed.remove("fixes").is_some());
    assert!(json.as_object_mut().unwrap().remove("fixing").is_some());
    let live = run.steps.clone();
    run = serde_json::from_value(json).unwrap();
    run.steps = live;
    found(&mut run, "a", vec![major("One")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
    refused(&mut run, loop_on());
}

#[test]
fn without_a_hand_over_nothing_is_sent() {
    let mut run = in_both_checks();
    let actions = found(&mut run, "a", vec![major("One")]);
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
}

#[test]
fn a_hand_over_lets_the_loop_run() {
    let mut run = new_run();
    ok(&mut run, Event::HandOver);
    assert!(run.factory.unwrap().fixes);
}

#[test]
fn a_new_decision_starts_from_zero() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    ok(&mut run, Event::AnalysisRedone { at: 9 });
    turn(&mut run, "solution", &proposal("Two"));
    ok(&mut run, approved(2));
    assert_eq!((run.fixing.rounds, run.fixing.hold), (0, None));
}

#[test]
fn disputes_do_not_hold_the_loop_up() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One"), in_file("b.go")]);
    ok(&mut run, started("code"));
    let two = format!("{DISPUTED}, {{\"finding\": 2, \"answer\": \"fixed\"}}");
    ok(&mut run, end("code", &answers(&two)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    let actions = found(&mut run, "b", vec![in_file("c.go")]);
    says(&actions, "code", &["R3 ·"]);
    fix(&mut run, "c");
    // Only then the user is asked.
    let actions = found(&mut run, "c", vec![]);
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
    // What they want done takes no round.
    ok(&mut run, Event::Disputes { fix: vec![1] });
    assert_eq!((run.fixing.rounds, run.fixing.hold), (2, None));
    fix(&mut run, "d");
    assert_eq!(found(&mut run, "d", vec![]), [notify(News::Ready, "ready")]);
}

#[test]
fn a_failed_review_holds_the_loop_but_does_not_end_it() {
    let mut run = looping();
    tests_end(&mut run, MISSING, "a");
    review_fails(&mut run, Failure::Missing);
    // Its findings are not sent alone.
    is(&run, "test-check", Found, None);
    is(&run, "review", NeedsYou, Some(Why::NoRevmux));
    let step = of("review");
    let actions = ok(&mut run, Event::SkipReview { step });
    says(&actions, "code", &["Old names stay"]);
    assert_eq!((run.fixing.rounds, run.fixing.hold), (1, None));
}

#[test]
fn a_task_done_in_jira_is_not_fixed_by_itself() {
    let mut run = looping();
    run.issue.status_category = "done".into();
    found(&mut run, "a", vec![major("One")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
}

/// All that is left are a minor finding and a dispute.
fn disputed() -> Run {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", &answers(DISPUTED)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    let minor = finding(Severity::Minor, "Small");
    let actions = found(&mut run, "b", vec![minor]);
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    run
}

#[test]
fn a_minor_one_beside_a_dispute_asks_nothing() {
    let mut run = disputed();
    ok(&mut run, Event::Disputes { fix: vec![] });
    assert!(run.is_ready());
    // Else it goes along.
    let mut run = disputed();
    let actions = ok(&mut run, Event::Disputes { fix: vec![1] });
    says(&actions, "code", &["R1 ·", "R2 ·"]);
}

#[test]
fn a_pause_leaves_the_question_there() {
    let mut run = disputed();
    ok(&mut run, Event::Pause);
    is(&run, "review", NeedsYou, Some(Why::Findings));
    ok(&mut run, Event::Continue);
    is(&run, "review", NeedsYou, Some(Why::Findings));
}

#[test]
fn what_was_reviewed_is_not_reviewed_again_by_a_click() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    let step = of("review");
    refused(&mut run, Event::Retry { step });
}

#[test]
fn accepting_settles_the_reason() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    ok(&mut run, accept_findings("review"));
    assert!(run.is_ready());
    fix(&mut run, "e");
    found(&mut run, "e", vec![in_file("e.go")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
}

#[test]
fn a_question_about_stored_data_keeps_go_on() {
    let mut run = in_code_of_both();
    hand(&mut run);
    let code_with = |run: &mut Run| {
        let touched = vec![crate::pipeline::stored::Touched {
            repo: "api".into(),
            file: "m.sql".into(),
            sign: "x".into(),
        }];
        let (step, check) = (of("code"), check_of(run, "code"));
        let commits = at("a");
        let clean = Event::Clean {
            step,
            check,
            commits,
            touched,
        };
        ok(run, clean);
        assert!(matches!(
            run.steps["code"].why,
            Some(Why::StoredData { .. })
        ));
    };
    turn(&mut run, "code", CODE);
    code_with(&mut run);
    // The files are looked at again: they may be others now.
    turn(&mut run, "code", "The column is empty, so nothing is lost.");
    code_with(&mut run);
    ok(&mut run, Event::StoredDataSeen { step: of("code") });
    is(&run, "code", Done, None);
}

#[test]
fn without_the_review_the_loop_is_the_users() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One")]);
    ok(&mut run, started("code"));
    ok(&mut run, end("code", &answers(FIXED)));
    clean_at(&mut run, "code", "b");
    let (step, tokens) = (of("review"), 10);
    ok(&mut run, Event::ReviewBegan { step, tokens });
    let step = of("review");
    ok(&mut run, Event::SkipReview { step });
    tests_end(&mut run, MISSING, "b");
    is(&run, "test-check", NeedsYou, Some(Why::Tests));
    ok(&mut run, Event::LoopOn { tokens: 10 });
    is(&run, "code", Working, None);
}

#[test]
fn after_the_user_has_decided_the_loop_is_theirs() {
    let mut run = used_up();
    found(&mut run, "d", vec![in_file("d.go")]);
    assert!(run.can_loop_on("review") && !run.can_loop_on("code"));
    let step = of("review");
    ok(&mut run, Event::SendFindings { step });
    fix(&mut run, "e");
    found(&mut run, "e", vec![in_file("e.go")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
    assert!(run.can_loop_on("review"));
}

#[test]
fn stored_data_in_commits_made_beside_waits_too() {
    let touched = || {
        vec![crate::pipeline::stored::Touched {
            repo: "api".into(),
            file: "m.sql".into(),
            sign: "x".into(),
        }]
    };
    let asks = || Some(Why::StoredData { files: touched() });
    let mut run = looping();
    tests_end(&mut run, PASSED, "a");
    review(&mut run, "a", vec![]);
    assert!(run.is_ready());
    ok(&mut run, Event::CheckAgain);
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(touched())));
    assert_eq!(actions, [notify(News::NeedsYou, "code")]);
    is(&run, "code", NeedsYou, asks());
    is(&run, "test-check", Waiting, None);
    assert!(!run.is_ready() && run.startable().is_empty());
    let actions = ok(&mut run, Event::StoredDataSeen { step: of("code") });
    says(&actions[1..], "test-check", &["no longer counts"]);
    // Once is enough.
    ok(&mut run, Event::Commits(at("c"), Ok(touched())));
    is(&run, "code", Done, None);

    // Both checks are stopped, whatever they do.
    let mut run = looping();
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(touched())));
    assert!(actions.contains(&Action::StopReview), "{actions:?}");
    assert!(actions.contains(&StopChat {
        chat: "test-check".into()
    }));
    is(&run, "code", NeedsYou, asks());

    // The user works beside it: nothing is asked without the hand-over.
    let mut run = in_both_checks();
    ok(&mut run, Event::Commits(at("b"), Ok(touched())));
    is(&run, "code", Done, None);
}

#[test]
fn new_commits_do_not_wipe_what_the_tests_miss() {
    let mut run = in_code_of_both();
    hand(&mut run);
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    super::checks::begin_check(&mut run);
    tests_end(&mut run, MISSING, "a");
    is(&run, "test-check", Found, None);
    begin_review(&mut run);
    // The user has committed something meanwhile.
    let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
    says(&actions[1..], "test-check", &["no longer counts"]);
    is(&run, "test-check", Working, None);
    review(&mut run, "b", vec![]);
    assert!(!run.is_ready());
}

#[test]
fn a_review_that_is_skipped_leaves_the_disputes() {
    let mut run = looping();
    found(&mut run, "a", vec![major("One"), major("Two")]);
    ok(&mut run, started("code"));
    let both = format!("{DISPUTED}, {{\"finding\": 2, \"answer\": \"fixed\"}}");
    ok(&mut run, end("code", &answers(&both)));
    clean_at(&mut run, "code", "b");
    begin_review(&mut run);
    tests_end(&mut run, PASSED, "b");
    review_fails(&mut run, Failure::Missing);
    let step = of("review");
    let actions = ok(&mut run, Event::SkipReview { step });
    assert_eq!(actions, [notify(News::NeedsYou, "review")]);
    is(&run, "review", NeedsYou, Some(Why::Findings));
    // What is called fixed is what the user goes without.
    assert!(run.can_settle());
    // One to be fixed after all is not covered by that.
    let mut sent = run.clone();
    ok(&mut run, Event::Disputes { fix: vec![] });
    assert!(run.is_ready() && run.steps["review"].skipped);

    ok(&mut sent, Event::Disputes { fix: vec![1] });
    ok(&mut sent, started("code"));
    ok(&mut sent, end("code", &answers(FIXED)));
    clean_at(&mut sent, "code", "b");
    assert!(!sent.is_ready());
    is(&sent, "review", NeedsYou, why_loop(LoopHold::NoCommit));
    let open: Vec<_> = sent.book.open().map(|f| f.id).collect();
    assert_eq!(open, [1]);
}

#[test]
fn a_diff_that_cannot_be_read_calls_the_user() {
    let mut run = looping();
    let unread = Err("api: no".to_string());
    ok(&mut run, Event::Commits(at("b"), unread));
    let message = "api: no".to_string();
    is(&run, "code", NeedsYou, Some(Why::Failed { message }));
    is(&run, "test-check", Waiting, None);
}

#[test]
fn stored_data_of_a_step_after_the_checks_holds_them_too() {
    let mut scheme = Scheme::default_scheme();
    let mut more = scheme.step("code").unwrap().clone();
    more.id = of("more");
    more.after = vec![of("test-check"), of("review")];
    let PipeKind::Agent {
        receives, result, ..
    } = &mut more.kind
    else {
        panic!();
    };
    receives.clear();
    *result = ResultKind::Text;
    scheme.steps.push(more);
    let ready = scheme.steps.iter_mut().find(|s| s.id == "ready").unwrap();
    ready.after = vec![of("more")];

    let mut run = run_of(scheme);
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    ok(&mut run, approved(1));
    hand(&mut run);
    begin_told(&mut run, "test-plan");
    ok(&mut run, end("test-plan", PLAN));
    begin(&mut run, "code");
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    super::checks::begin_check(&mut run);
    begin_review(&mut run);
    tests_end(&mut run, PASSED, "a");
    review(&mut run, "a", vec![]);
    begin(&mut run, "more");
    let asked = |run: &mut Run| {
        let touched = vec![crate::pipeline::stored::Touched {
            repo: "api".into(),
            file: "m.sql".into(),
            sign: "x".into(),
        }];
        let clean = Event::Clean {
            step: of("more"),
            check: check_of(run, "more"),
            commits: at("b"),
            touched,
        };
        assert_eq!(ok(run, clean), [notify(News::NeedsYou, "more")]);
        is(run, "test-check", Waiting, None);
        assert_eq!(run.startable(), [""; 0]);
    };
    ok(&mut run, end("more", TEXT));
    asked(&mut run);
    // Nor while the user talks about it.
    assert_eq!(ok(&mut run, started("more")), []);
    is(&run, "test-check", Waiting, None);
    ok(&mut run, end("more", "Nothing is lost."));
    asked(&mut run);
    let actions = ok(&mut run, Event::StoredDataSeen { step: of("more") });
    says(&actions[1..], "test-check", &["no longer counts"]);
    begin_review(&mut run);
    tests_end(&mut run, PASSED, "b");
    review(&mut run, "b", vec![]);
    assert!(run.is_ready());
}
