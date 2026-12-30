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
    says(
        &actions,
        "code/web",
        &["You cannot have api: another agent"],
    );
    ok(&mut run, end("code/web", &needs("docs")));
    let step = "code/web".to_string();
    let places = vec![place("docs")];
    ok(&mut run, Event::ReposAdded { step, places });
    assert!(run.owns("code/web", "docs") && !run.owns("code/proto", "docs"));
    // Once given, it is refused to who asks later.
    begin(&mut run, "code/proto");
    let actions = turn(&mut run, "code/proto", &needs("docs"));
    says(
        &actions,
        "code/proto",
        &["You cannot have docs: another agent"],
    );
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

/// A solution with these parts: `web`, or `web<docs` for one after another.
fn solution_of(parts: &[&str]) -> String {
    let split = |p: &&str| {
        let (repo, after) = p.split_once('<').unwrap_or((p, ""));
        (repo.to_string(), after.to_string())
    };
    let parts: Vec<_> = parts.iter().map(split).collect();
    let repos = parts.iter().map(|(r, _)| format!(r#"{{"name": "{r}"}}"#));
    let does = parts.iter().map(|(repo, after)| {
        let after = after.split(',').filter(|a| !a.is_empty());
        let after: Vec<_> = after.map(|a| format!("\"{a}\"")).collect();
        format!(
            r#"{{"repo": "{repo}", "does": "Do", "after": [{}]}}"#,
            after.join(", ")
        )
    });
    format!(
        "```jirmux-result\n{{\"text\": \"New {}\", \"repos\": [{}], \"decisions\": [], \"parts\": [{}]}}\n```",
        parts.len(),
        repos.collect::<Vec<_>>().join(", "),
        does.collect::<Vec<_>>().join(", ")
    )
}

/// The Architect offers it, and the user approves it.
fn anew(run: &mut Run, parts: &[&str]) -> Vec<Action> {
    let text = solution_of(parts);
    turn(run, "solution", &text);
    let repos: Vec<_> = parts.iter().map(|p| p.split('<').next().unwrap()).collect();
    let actions = ok(run, approve(run.solution_version, &repos));
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
    actions
}

/// `web` is at work, and was given `docs`.
fn given_docs(scheme: Scheme) -> Run {
    let mut run = in_parts(scheme);
    begin(&mut run, "code/web");
    turn(&mut run, "code/web", &needs("docs"));
    let step = "code/web".to_string();
    let places = vec![place("docs")];
    ok(&mut run, Event::ReposAdded { step, places });
    run
}

fn after<'a>(run: &'a Run, repo: &str) -> &'a [String] {
    &run.scheme.step(&format!("code/{repo}")).unwrap().after[1..]
}

#[test]
fn a_repository_taken_away_waits_for_its_old_part_in_later_solutions_too() {
    let mut run = given_docs(Scheme::plain());
    anew(&mut run, &["web", "docs"]);
    assert_eq!(after(&run, "docs"), ["code/web"]);
    anew(&mut run, &["web", "docs", "api"]);
    assert_eq!(after(&run, "docs"), ["code/web"]);
    assert_eq!(run.startable(), ["code/api"]);
    // Also when nobody is to do it for a while, or no parts are named.
    anew(&mut run, &["web", "api"]);
    assert!(run.owns("code/web", "docs"));
    anew(&mut run, &["web", "docs", "api"]);
    assert_eq!(after(&run, "docs"), ["code/web"]);
    let text = r#"```jirmux-result
{"text": "Plain", "repos": [{"name": "web"}, {"name": "docs"}], "decisions": []}
```"#;
    turn(&mut run, "solution", text);
    let version = run.solution_version;
    ok(&mut run, approve(version, &["web", "docs"]));
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
    assert_eq!(after(&run, "docs"), ["code/web"]);
    assert_eq!(run.startable(), Vec::<String>::new());
}

#[test]
fn who_loses_a_repository_still_waits_for_the_others() {
    let mut run = given_docs(Scheme::plain());
    anew(
        &mut run,
        &["docs", "proto", "api<docs", "web<proto,api,docs"],
    );
    assert_eq!(after(&run, "web"), ["code/proto"]);
    assert_eq!(after(&run, "docs"), ["code/web"]);
    assert_eq!(run.startable(), ["code/proto"]);
}

#[test]
fn a_part_at_work_stops_for_a_new_one_before_it() {
    let mut run = in_parts(Scheme::plain());
    begin_told(&mut run, "code/web");
    let actions = anew(&mut run, &["docs", "web<docs"]);
    assert_eq!(actions, [stop("code/web")]);
    is(&run, "code/web", Waiting, None);
    assert_eq!(run.startable(), ["code/docs"]);
}

#[test]
fn the_order_goes_through_a_part_that_is_gone() {
    let mut run = run_of(Scheme::plain());
    begin(&mut run, "solution");
    turn(
        &mut run,
        "solution",
        &solution_of(&["proto", "api<proto", "web<api"]),
    );
    ok(&mut run, approve(1, &ALL));
    begin(&mut run, "code/proto");
    let text = r#"```jirmux-result
{"text": "Less", "repos": [{"name": "proto"}, {"name": "web"}], "decisions": []}
```"#;
    turn(&mut run, "solution", text);
    ok(&mut run, approve(2, &["proto", "web"]));
    assert_eq!(after(&run, "web"), ["code/proto"]);
    // Nobody is told to work where no part is.
    assert_eq!(run.places_of("code/proto").len(), 1);
    assert_eq!(run.places_to_check("code/proto").len(), 2);
}

#[test]
fn only_one_of_two_that_ask_gets_a_repository() {
    let mut run = in_parts(Scheme::plain());
    for part in ["code/proto", "code/web"] {
        begin(&mut run, part);
        turn(&mut run, part, &needs("docs"));
    }
    let added = |step: &str| Event::ReposAdded {
        step: step.into(),
        places: vec![place("docs")],
    };
    ok(&mut run, added("code/proto"));
    refused(&mut run, added("code/web"));
    assert_eq!(run.scheme.check(&run.agents), Ok(()));
}

#[test]
fn a_new_part_is_told_the_findings_it_has_to_answer() {
    let mut run = given_docs(Scheme::without_tests());
    turn(&mut run, "code/web", &done("web"));
    let step = "code/web".to_string();
    let check = check_of(&run, &step);
    let of_web = commits(&[("web", "a"), ("docs", "a")]);
    let touched = Vec::new();
    ok(
        &mut run,
        Event::Clean {
            step,
            check,
            commits: of_web,
            touched,
        },
    );
    do_part(&mut run, "proto", "a");
    do_part(&mut run, "api", "a");
    ok(&mut run, super::checks::began());
    let check = check_of(&run, "review");
    let reports = vec![report("docs", "a", vec![found_in("docs")])];
    let all = commits(&ALL.map(|r| (r, "a")));
    let all = all.into_iter().chain(commits(&[("docs", "a")])).collect();
    let found = Ok(Reviewed {
        reports,
        commits: all,
    });
    let actions = ok(&mut run, super::checks::outcome(check, found));
    says(&actions, "code/web", &["R1 ·"]);
    anew(&mut run, &["web", "docs"]);
    ok(&mut run, end("code/web", &done("web")));
    clean_part(&mut run, "web", "b");
    begin(&mut run, "code/docs");
    let told = first_message(&run, "code/docs");
    assert!(told.contains("R1 ·"), "{told}");
}

#[test]
fn stored_data_beside_the_pipeline_is_asked_where_it_is() {
    let mut run = in_parts(Scheme::without_tests());
    for repo in ALL {
        do_part(&mut run, repo, "a");
    }
    let touched = |repo: &str| Touched {
        repo: repo.into(),
        file: "migrations/1.sql".into(),
        sign: "a migration".into(),
    };
    let commits = commits(&ALL.map(|r| (r, "b")));
    let touched = Ok(vec![touched("api"), touched("proto")]);
    ok(&mut run, Event::Commits(commits, touched));
    is(&run, "code/web", Done, None);
    for (step, repo) in [("code/api", "api"), ("code/proto", "proto")] {
        let Some(Why::StoredData { files }) = &run.steps[step].why else {
            panic!("{:?}", run.steps[step]);
        };
        assert_eq!((files.len(), files[0].repo.as_str()), (1, repo));
    }
}

#[test]
fn an_offer_loses_its_parts_when_the_task_is_begun_as_a_whole() {
    let mut run = at_approval();
    ok(&mut run, approved(1));
    turn(&mut run, "solution", &divided("Two"));
    let version = run.solution_version;
    assert_eq!(run.offered.as_ref().unwrap().parts.len(), 3);
    begin(&mut run, "code");
    assert_eq!(run.offered.as_ref().unwrap().parts, []);
    // The card has changed.
    refused(&mut run, approve(version, &ALL));
    ok(&mut run, approve(version + 1, &ALL));
}

#[test]
fn parts_in_a_circle_in_a_file_do_not_count() {
    let mut run = at_approval();
    let Some(StepResult::Solution(solution)) = &mut run.steps.get_mut("solution").unwrap().result
    else {
        panic!()
    };
    let part = |repo: &str, after: &str| crate::pipeline::result::Part {
        repo: repo.into(),
        does: "Do".into(),
        after: vec![after.into()],
    };
    solution.parts = vec![part("api", "web"), part("web", "api")];
    ok(&mut run, approve(1, &["api", "web"]));
    assert!(run.undivided.is_none());
}

#[test]
fn a_part_that_asks_for_what_another_has_ends_at_the_user() {
    let mut run = in_parts(Scheme::plain());
    begin(&mut run, "code/web");
    for _ in 0..SEND_BACK {
        let actions = turn(&mut run, "code/web", &needs("api"));
        says(&actions, "code/web", &["You cannot have api"]);
    }
    let actions = turn(&mut run, "code/web", &needs("api"));
    assert_eq!(actions, [notify(News::NeedsYou, "code/web")]);
    is(&run, "code/web", NeedsYou, Some(Why::Question));

    // Also when a remark of the user's led to it: it has to report again.
    let mut run = in_parts(Scheme::plain());
    do_part(&mut run, "web", "w");
    ok(&mut run, started("code/web"));
    let actions = ok(&mut run, end("code/web", &needs("api")));
    says(&actions, "code/web", &["You cannot have api"]);
    turn(&mut run, "code/web", QUESTION);
    is(&run, "code/web", NeedsYou, Some(Why::Question));
}

#[test]
fn a_part_takes_back_what_its_solution_does_not_want() {
    let mut run = given_docs(Scheme::plain());
    let text = r#"```jirmux-result
{"text": "Docs", "repos": [{"name": "docs"}, {"name": "api"}], "decisions": []}
```"#;
    turn(&mut run, "solution", text);
    let actions = ok(&mut run, approve(2, &["docs", "api"]));
    says(
        &actions,
        "code/web",
        &["the work in web, docs", "changes nothing in web any more"],
    );
}

#[test]
fn what_was_taken_away_is_not_told_as_added() {
    let mut run = given_docs(Scheme::plain());
    assert!(
        prompts::owed(&run, "code/web", &[Owed::ReposAdded(vec!["docs".into()])]).contains("docs")
    );
    anew(&mut run, &["web", "docs"]);
    let owed = [Owed::ReposAdded(vec!["docs".into()])];
    assert_eq!(prompts::owed(&run, "code/web", &owed), "");
}

#[test]
fn a_part_that_has_begun_is_told_what_came_before_it_too() {
    let mut run = in_parts(Scheme::plain());
    do_part(&mut run, "proto", "p");
    begin_told(&mut run, "code/api");
    let actions = anew(&mut run, &["proto", "api<proto"]);
    assert!(actions.contains(&stop("code/api")), "{actions:?}");
    ok(&mut run, stopped("code/api"));
    let differs = done("proto").replace("\"D\"", "\"The field is max_items\"");
    ok(&mut run, end("code/proto", &differs));
    let actions = clean_part(&mut run, "proto", "p2");
    says(
        &actions,
        "code/api",
        &["The result of the step \"proto\"", "The field is max_items"],
    );
}

#[test]
fn a_part_leaves_nothing_uncommitted_in_what_it_lost() {
    let mut run = given_docs(Scheme::plain());
    let actions = anew(&mut run, &["web", "docs"]);
    says(&actions, "code/web", &["docs is another part now"]);
    let repos = |run: &Run, id: &str| {
        let places = run.places_to_check(id).into_iter();
        places.map(|p| p.repo).collect::<Vec<_>>()
    };
    let of_web = repos(&run, "code/web");
    let open = run.places_open_to("code/web");
    assert!(open.contains(&place("docs")) && !run.places_of("code/web").contains(&place("docs")));
    assert!(of_web.contains(&"docs".into()) && of_web.contains(&"web".into()));
    turn(&mut run, "code/web", &done("web"));
    clean_part(&mut run, "web", "w");
    begin(&mut run, "code/docs");
    assert!(!repos(&run, "code/web").contains(&"docs".into()));
    assert!(repos(&run, "code/docs").contains(&"docs".into()));
}

#[test]
fn a_dispute_of_what_another_part_has_now_holds_nobody_up() {
    let mut run = in_review();
    review_ends(&mut run, "a", vec![found_in("web")]);
    run.book.findings[0].must_fix = true;
    let answers = [crate::pipeline::findings::FindingAnswer {
        finding: 1,
        answer: crate::pipeline::findings::Answered::Disputed,
        why: "No".into(),
    }];
    assert!(run.book.fault(&answers, |repo| repo == "web").is_some());
    assert_eq!(run.book.fault(&answers, |repo| repo == "api"), None);
}
