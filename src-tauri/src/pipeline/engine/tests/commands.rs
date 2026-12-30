//! Steps that run a command, beside the review.

use super::checks::*;
use super::*;
use crate::pipeline::command_step::{CommandOutcome, CommandRun};
use PipeState::Found;

const LINT: &str = "lint";

fn commanded(run: &Run, commit: &str, output: Option<&str>) -> Event {
    let ran = CommandRun {
        repo: of("api"),
        outcome: match output {
            Some(_) => CommandOutcome::Failed { code: 1 },
            None => CommandOutcome::Passed,
        },
        output: output.unwrap_or_default().into(),
    };
    let (runs, commits) = (vec![ran], at(commit));
    ended_so(run, Ok(Commanded { runs, commits }))
}

fn ended_so(run: &Run, outcome: Result<Commanded, Broken>) -> Event {
    Event::CommandEnded {
        step: of(LINT),
        check: check_of(run, LINT),
        outcome,
    }
}

fn begin_lint(run: &mut Run) {
    let step = of(LINT);
    let actions = ok(run, Event::CommandBegan { step });
    let (step, check) = (of(LINT), check_of(run, LINT));
    assert_eq!(actions, [Action::Command { step, check }]);
    is(run, LINT, Working, None);
}

/// Code is done at `a`, and both are at work. `fixes`: what is found goes back by
/// itself.
fn linting(fixes: bool) -> Run {
    let mut scheme = Scheme::default_scheme();
    scheme.steps.retain(|s| !s.id.starts_with("test-"));
    for step in &mut scheme.steps {
        step.after.retain(|id| !id.starts_with("test-"));
        if let PipeKind::Agent { receives, .. } = &mut step.kind {
            receives.clear();
        }
    }
    let mut run = run_of(scheme);
    begin(&mut run, "solution");
    turn(&mut run, "solution", &proposal("One"));
    approve_alone(&mut run);
    run.factory = Some(HandOver {
        at: 1,
        analysis_at: 5,
        hold: None,
        fixes,
    });
    begin(&mut run, "code");
    turn(&mut run, "code", CODE);
    clean_at(&mut run, "code", "a");
    assert_eq!(run.startable(), [REVIEW, LINT]);
    begin_review(&mut run);
    begin_lint(&mut run);
    run
}

#[test]
fn a_command_that_passes_is_done() {
    let mut run = linting(true);
    let event = commanded(&run, "a", None);
    ok(&mut run, event);
    is(&run, LINT, Done, None);
    assert!(!run.is_ready());
    review(&mut run, "a", vec![]);
    assert!(run.is_ready());
}

#[test]
fn its_failure_goes_back_together_with_the_review() {
    let mut run = linting(true);
    let event = commanded(&run, "a", Some("a.go:1 unused"));
    assert_eq!(ok(&mut run, event), []);
    is(&run, LINT, Found, None);
    let actions = review(&mut run, "a", vec![major("One")]);
    says(
        &actions,
        "code",
        &["golangci-lint", "    a.go:1 unused", "R1 ·"],
    );
    is(&run, LINT, Waiting, None);
    assert_eq!(run.fixing.rounds, 1);
}

#[test]
fn another_output_is_progress_and_the_same_is_none() {
    let mut run = linting(true);
    let round = |run: &mut Run, commit: &str, output: &str| {
        let event = commanded(run, commit, Some(output));
        ok(run, event);
        review(run, commit, vec![])
    };
    says(&round(&mut run, "a", "2 issues"), "code", &["2 issues"]);
    for commit in ["b", "c"] {
        ok(&mut run, started("code"));
        ok(&mut run, end("code", CODE));
        clean_at(&mut run, "code", commit);
        begin_review(&mut run);
        begin_lint(&mut run);
        let actions = round(&mut run, commit, "1 issue");
        if commit == "b" {
            says(&actions, "code", &["1 issue"]);
        }
    }
    let hold = crate::pipeline::fixing::LoopHold::NoProgress;
    is(&run, LINT, NeedsYou, Some(Why::Loop { hold }));
}

#[test]
fn without_the_loop_it_is_the_users() {
    let mut run = linting(false);
    review(&mut run, "a", vec![]);
    let event = commanded(&run, "a", Some("bad"));
    assert_eq!(ok(&mut run, event), [notify(News::NeedsYou, LINT)]);
    is(&run, LINT, NeedsYou, Some(Why::Command));
    // Check again, though the commits are the same.
    let mut again = run.clone();
    ok(&mut again, retry(LINT));
    assert_eq!(again.startable(), [LINT]);
    let mut sent = run.clone();
    says(&ok(&mut sent, send_findings(LINT)), "code", &["bad"]);
    ok(&mut run, accept_findings(LINT));
    assert!(run.is_ready() && run.steps[LINT].accepted);
}

#[test]
fn one_that_could_not_run_is_no_finding() {
    let mut run = linting(true);
    review(&mut run, "a", vec![major("One")]);
    let event = ended_so(&run, Err(Broken::Other("not found".into())));
    assert_eq!(ok(&mut run, event), [notify(News::NeedsYou, LINT)]);
    is(&run, LINT, NeedsYou, failed("not found"));
    // The rule waits: another run may find something.
    is(&run, REVIEW, Found, None);
    let mut again = run.clone();
    ok(&mut again, retry(LINT));
    assert_eq!(again.startable(), [LINT]);
    // The user does without it: what the review has found goes back.
    let step = of(LINT);
    says(&ok(&mut run, Event::SkipReview { step }), "code", &["R1 ·"]);
}

#[test]
fn a_skipped_command_is_done() {
    let mut run = linting(true);
    review(&mut run, "a", vec![]);
    let event = ended_so(&run, Err(Broken::Other("not found".into())));
    ok(&mut run, event);
    let step = of(LINT);
    ok(&mut run, Event::SkipReview { step });
    assert!(run.is_ready() && run.steps[LINT].skipped);
}

#[test]
fn one_that_comes_late_does_not_count() {
    let mut run = linting(true);
    let late = commanded(&run, "a", Some("old"));
    let actions = ok(&mut run, started("code"));
    assert!(actions.contains(&stop_own(LINT)), "{actions:?}");
    assert!(actions.contains(&stop_own(REVIEW)), "{actions:?}");
    is(&run, LINT, Waiting, None);
    ignored(&mut run, late);
}

#[test]
fn a_stop_and_a_restart() {
    let mut run = linting(true);
    let actions = ok(&mut run, Event::Stop);
    assert_eq!(actions, [stop_own(REVIEW), stop_own(LINT)]);
    is(&run, LINT, Interrupted, Some(Why::Stopped));
    ok(&mut run, Event::Continue);
    assert_eq!(run.startable(), [REVIEW, LINT]);
    // It costs nothing: at every start by itself, unlike the review.
    for _ in 0..2 {
        begin_lint(&mut run);
        run = run.at_rest();
        ok(&mut run, Event::Restarted);
        is(&run, LINT, Waiting, None);
    }
}

#[test]
fn who_writes_the_code_knows_the_command() {
    let run = linting(true);
    let said = first_message(&run, "code");
    assert!(said.contains("golangci-lint run") && said.contains("`.golangci.yml`"));
    assert!(said.contains("JIRMUX_START"), "{said}");
}
