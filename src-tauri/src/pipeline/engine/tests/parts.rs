//! A task in parts.

use super::checks::{finding, report};
use super::*;
use crate::pipeline::findings::{Finding, Severity};

/// `web` stands alone, `api` waits for `proto`.
fn divided(text: &str) -> String {
    format!(
        r#"```jirmux-result
{{"text": "{text}", "repos": [{{"name": "proto"}}, {{"name": "api"}}, {{"name": "web"}}], "decisions": [],
"parts": [{{"repo": "proto", "does": "Add the field"}}, {{"repo": "api", "does": "Fill it", "after": ["proto"]}},
{{"repo": "web", "does": "Show it"}}]}}
```"#
    )
}

/// The same task without `web`, and `more` in its block.
fn smaller(more: &str) -> String {
    format!(
        "```jirmux-result\n{{\"text\": \"Less\", \"repos\": [{{\"name\": \"proto\"}}, \
         {{\"name\": \"api\"}}], \"decisions\": []{more}}}\n```"
    )
}

fn done(repo: &str) -> String {
    format!("```jirmux-result\n{{\"repos\": [{{\"repo\": \"{repo}\", \"done\": \"D\"}}]}}\n```")
}

fn needs(repo: &str) -> String {
    format!("```jirmux-result\n{{\"needs_repos\": [{{\"name\": \"{repo}\"}}]}}\n```")
}

fn approve(version: u32, repos: &[&str]) -> Event {
    Event::Approved {
        version,
        places: repos.iter().map(|r| place(r)).collect(),
        picks: Vec::new(),
    }
}

const ALL: [&str; 3] = ["proto", "api", "web"];

/// Approved with its parts, in `scheme`.
fn in_parts(scheme: Scheme) -> Run {
    let mut run = run_of(scheme);
    begin(&mut run, "solution");
    turn(&mut run, "solution", &divided("One"));
    ok(&mut run, approve(1, &ALL));
    run
}

fn commits(pairs: &[(&str, &str)]) -> Commits {
    let pairs = pairs.iter();
    pairs
        .map(|(r, at)| (r.to_string(), at.to_string()))
        .collect()
}

fn clean_part(run: &mut Run, repo: &str, commit: &str) -> Vec<Action> {
    let step = format!("code/{repo}");
    let check = check_of(run, &step);
    let commits = commits(&[(repo, commit)]);
    let touched = Vec::new();
    ok(
        run,
        Event::Clean {
            step,
            check,
            commits,
            touched,
        },
    )
}

/// The part begins and is done, at `commit`.
fn do_part(run: &mut Run, repo: &str, commit: &str) {
    let step = format!("code/{repo}");
    begin(run, &step);
    turn(run, &step, &done(repo));
    clean_part(run, repo, commit);
    is(run, &step, Done, None);
}

fn ids(run: &Run) -> Vec<&str> {
    run.scheme.steps.iter().map(|s| s.id.as_str()).collect()
}

/// All parts are done and the review is at work; findings go back by themselves.
fn in_review() -> Run {
    let mut run = in_parts(Scheme::without_tests());
    for repo in ALL {
        do_part(&mut run, repo, "a");
    }
    ok(&mut run, super::checks::began());
    run
}

fn review_ends(run: &mut Run, commit: &str, found: Vec<Finding>) -> Vec<Action> {
    let of = |repo: &str| {
        let mut mine = found.clone();
        mine.retain(|f| f.repo == repo);
        report(repo, commit, mine)
    };
    let reports = ALL.map(of).to_vec();
    let commits = commits(&ALL.map(|r| (r, commit)));
    let check = check_of(run, "review");
    ok(
        run,
        super::checks::outcome(check, Ok(Reviewed { reports, commits })),
    )
}

fn found_in(repo: &str) -> Finding {
    Finding {
        repo: repo.into(),
        ..finding(Severity::Major, "It breaks")
    }
}

#[test]
fn parts_that_wait_for_nobody_go_side_by_side() {
    let mut run = in_parts(Scheme::plain());
    assert!(!ids(&run).contains(&"code"));
    assert_eq!(run.startable(), ["code/proto", "code/web"]);
    begin(&mut run, "code/web");
    do_part(&mut run, "proto", "p");
    assert_eq!(run.startable(), ["code/api"]);
    assert_eq!(run.parts_at_work(), 1);
    do_part(&mut run, "api", "a");
    assert!(!run.is_ready());
    turn(&mut run, "code/web", &done("web"));
    clean_part(&mut run, "web", "w");
    assert!(run.is_ready());
    let all = commits(&[("proto", "p"), ("api", "a"), ("web", "w")]);
    assert_eq!((&run.commits, &run.scanned), (&all, &all));
    // It is read from a file as it is.
    let saved = serde_json::to_string(&run).unwrap();
    assert_eq!(
        serde_json::from_str::<Run>(&saved).unwrap(),
        run.clone().at_rest()
    );
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
}

#[test]
fn a_part_is_told_what_is_its_own() {
    let mut run = in_parts(Scheme::without_command());
    begin_told(&mut run, "test-plan");
    let plan = r#"```jirmux-result
{"points": [{"repo": "proto", "check": "Old names stay"}, {"repo": "web", "check": "It is shown"}]}
```"#;
    ok(&mut run, end("test-plan", plan));
    do_part(&mut run, "proto", "p");
    begin(&mut run, "code/api");
    let told = first_message(&run, "code/api");
    for part in [
        "the work in api",
        "- proto: done before yours; read only at /w/K-1/proto",
        "- web: written at the same time",
        "Work in:\n- api: /w/K-1/api\n",
        "The result of the step \"proto\"",
        "- api (after proto): Fill it",
        "Unit tests have nothing to check.",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    let web = first_message(&run, "code/web");
    assert!(web.contains("2. web: It is shown") && !web.contains("Old names stay"));
    let proto = first_message(&run, "code/proto");
    assert!(proto.contains("- api: begins after yours"), "{proto}");
}

#[test]
fn a_finding_goes_to_the_part_of_its_repository() {
    let mut run = in_review();
    let actions = review_ends(&mut run, "a", vec![found_in("web")]);
    says(&actions, "code/web", &["R1 ·"]);
    is(&run, "code/proto", Done, None);

    // In two of which one waits for the other: it is told once that one is done.
    let mut run = in_review();
    let actions = review_ends(&mut run, "a", vec![found_in("api"), found_in("proto")]);
    says(&actions, "code/proto", &["· proto ·"]);
    is(&run, "code/api", Waiting, None);
    let proto = run
        .book
        .findings
        .iter()
        .find(|f| f.repo == "proto")
        .unwrap()
        .id;
    let answer = |id: u32| {
        format!(
            "```jirmux-result\n{{\"repos\": [{{\"repo\": \"x\"}}], \"answers\": [{{\"finding\": {id}, \"answer\": \"fixed\"}}]}}\n```"
        )
    };
    // It has to answer its own, and no other.
    let bad = turn(&mut run, "code/proto", &done("proto"));
    says(
        &bad,
        "code/proto",
        &[&format!("says nothing about R{proto}")],
    );
    ok(&mut run, end("code/proto", &answer(proto)));
    let actions = clean_part(&mut run, "proto", "b");
    says(&actions, "code/api", &["· api ·"]);
}

#[test]
fn a_failure_goes_to_the_part_it_names_or_to_all() {
    let run = in_parts(Scheme::plain());
    let check = crate::pipeline::result::TestCheck {
        points: Vec::new(),
        failures: vec!["api: TestA".into(), "web-old does not build".into()],
    };
    let of = |repo: &str| run.check_for(&format!("code/{repo}"), &check).failures;
    assert_eq!(of("api").len(), 2);
    assert_eq!(of("web"), ["web-old does not build"]);
}

#[test]
fn no_part_gets_what_another_has() {
    let mut run = in_parts(Scheme::plain());
    begin(&mut run, "code/web");
    let actions = turn(&mut run, "code/web", &needs("api"));
    says(&actions, "code/web", &["another agent changes api"]);
    ok(&mut run, end("code/web", &needs("docs")));
    let step = "code/web".to_string();
    let places = vec![place("docs")];
    ok(&mut run, Event::ReposAdded { step, places });
    assert!(run.owns("code/web", "docs") && !run.owns("code/proto", "docs"));
    // Once given, it is refused to who asks later.
    begin(&mut run, "code/proto");
    let actions = turn(&mut run, "code/proto", &needs("docs"));
    says(&actions, "code/proto", &["another agent changes docs"]);
}

#[test]
fn a_new_solution_keeps_the_parts_that_have_begun() {
    let mut run = in_parts(Scheme::plain());
    begin_told(&mut run, "code/web");
    turn(&mut run, "solution", &smaller(""));
    let actions = ok(&mut run, approve(2, &["proto", "api"]));
    says(
        &actions,
        "code/web",
        &["changes nothing in web any more", "Work in:\n- web:"],
    );
    // The order there was stays, though the new one names no parts.
    assert_eq!(run.startable(), ["code/proto"]);
    assert_eq!(
        run.scheme.step("code/api").unwrap().after,
        ["approval", "code/proto"]
    );
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
}

#[test]
fn a_part_that_has_not_begun_goes_with_its_solution() {
    let mut run = in_parts(Scheme::plain());
    ok(&mut run, Event::Pause);
    turn(&mut run, "solution", &smaller(""));
    ok(&mut run, approve(2, &["proto", "api"]));
    assert_eq!(run.undivided, None);
    assert_eq!(
        ids(&run),
        ["analysis", "solution", "approval", "code", "ready"]
    );
    assert_eq!(run.steps.len(), 5);
}

#[test]
fn a_task_begun_as_a_whole_stays_whole() {
    let mut run = in_code();
    turn(&mut run, "solution", &divided("Two"));
    let version = run.solution_version;
    assert_eq!(run.offered.as_ref().unwrap().parts, []);
    ok(&mut run, approve(version, &ALL));
    assert!(ids(&run).contains(&"code") && run.undivided.is_none());
}

#[test]
fn a_repository_that_is_given_away_is_never_changed_by_two() {
    let mut run = in_parts(Scheme::plain());
    begin(&mut run, "code/web");
    turn(&mut run, "code/web", &needs("docs"));
    let step = "code/web".to_string();
    let places = vec![place("docs")];
    ok(&mut run, Event::ReposAdded { step, places });
    let two = r#"```jirmux-result
{"text": "Two", "repos": [{"name": "web"}, {"name": "docs"}], "decisions": [],
"parts": [{"repo": "docs", "does": "Write"}, {"repo": "web", "does": "Show", "after": ["docs"]}]}
```"#;
    turn(&mut run, "solution", two);
    ok(&mut run, approve(2, &["web", "docs"]));
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
    assert!(run.owns("code/docs", "docs") && !run.owns("code/web", "docs"));
    // It may still be at work there.
    assert_eq!(run.startable(), Vec::<String>::new());
    is(&run, "code/web", Working, None);
}

#[test]
fn a_changed_plan_wakes_only_the_parts_it_changes_for() {
    let mut run = in_parts(Scheme::without_command());
    let plan = |check: &str| {
        format!(
            "```jirmux-result\n{{\"points\": [{{\"repo\": \"proto\", \"check\": \"Same\"}}, \
             {{\"repo\": \"web\", \"check\": \"{check}\"}}]}}\n```"
        )
    };
    begin(&mut run, "test-plan");
    turn(&mut run, "test-plan", &plan("One"));
    do_part(&mut run, "proto", "p");
    do_part(&mut run, "web", "w");
    let actions = turn(&mut run, "test-plan", &plan("Two"));
    says(&actions, "code/web", &["web: Two"]);
    is(&run, "code/proto", Done, None);
}
