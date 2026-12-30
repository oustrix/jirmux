//! What a test plan and the check of one have to hold, and which commands prove
//! that tests ran: what Claude Code ran is looked at, not what the agent says.

use std::path::{Component, Path};

use super::engine::Place;
use super::result::{Solution, TestCheck, TestPlan, Verdict};
use crate::chat::manager::Ran;

/// Which command counts, for the agent: `test_run` in words.
pub const COUNTS: &str = "jirmux counts a command only when its exit code tells how the tests \
     went: `cd <worktree> && <command>`, with the whole path each time, even if you are there \
     already, in the foreground and with nothing beside it, so no pipe, `;`, `&`, `||`, `<`, \
     `>`, brackets, comment or second line, and no `$` or backticks. A pattern with such characters goes in single quotes.";

/// Keeps a run of a test command, also one that does not count; the last run of
/// each tells.
pub fn note(kept: &mut Vec<Ran>, ran: &Ran, commands: &[String]) {
    if commands.iter().any(|c| ran.command.contains(c.as_str())) {
        kept.retain(|k| k.command != ran.command);
        kept.push(ran.clone());
    }
}

/// Why the plan cannot be taken.
pub fn plan_fault(plan: &TestPlan, approved: &Solution) -> Option<String> {
    let repos: Vec<&str> = approved.repos.iter().map(|r| r.name.as_str()).collect();
    let stray = plan
        .points
        .iter()
        .find(|p| !repos.contains(&p.repo.as_str()))?;
    Some(format!(
        "the point {} names the repository `{}`, and the solution changes only: {}",
        stray.id,
        stray.repo,
        repos.join(", ")
    ))
}

/// Why the check cannot be taken. `ran`: noted since the check was asked for;
/// `commands`: those of the agent.
pub fn check_fault(
    check: &TestCheck,
    plan: &TestPlan,
    ran: &[Ran],
    places: &[Place],
    commands: &[String],
) -> Option<String> {
    for point in &check.points {
        if !plan.points.iter().any(|p| p.id == point.id) {
            return Some(format!("the plan has no point {}", point.id));
        }
        if point.verdict != Verdict::Missing && point.test.trim().is_empty() {
            return Some(format!("the point {} does not name its `test`", point.id));
        }
    }
    let counts = |ran: &Ran| test_run(&ran.command, places, commands);
    let tests = ran.iter().filter_map(|r| Some((counts(r)?, r)));
    let tests: Vec<(&str, &Ran)> = tests.collect();
    for point in &plan.points {
        let mut verdicts = check.points.iter().filter(|p| p.id == point.id);
        let Some(first) = verdicts.next() else {
            return Some(format!("the point {} has no verdict", point.id));
        };
        if verdicts.next().is_some() {
            return Some(format!("the point {} has two verdicts", point.id));
        }
        if first.verdict == Verdict::Passed && !tests.iter().any(|(repo, _)| *repo == point.repo) {
            // A shell stays in its folder: without `cd` nobody sees where it ran.
            let missed = ran.iter().rfind(|r| counts(r).is_none());
            let missed = missed.map(|r| format!(" This one does not count: `{}`.", r.command));
            return Some(format!(
                "the point {} is `passed`, but no test command that counts ran in {}.{} {COUNTS}",
                point.id,
                point.repo,
                missed.unwrap_or_default()
            ));
        }
    }
    let told =
        !check.failures.is_empty() || check.points.iter().any(|p| p.verdict == Verdict::Failed);
    let failed = tests.iter().find(|(_, ran)| !ran.ok).filter(|_| !told)?;
    Some(format!(
        "`{}` failed, but no point is `failed` and `failures` is empty",
        failed.1.command
    ))
}

/// The repository in which the command ran tests, when its exit code tells how
/// they went: `cd <a worktree> && <one of commands> …`, and nothing beside it.
fn test_run<'a>(command: &str, places: &'a [Place], commands: &[String]) -> Option<&'a str> {
    let (dir, test) = split_cd(command.trim())?;
    let test = test.strip_suffix("2>&1").unwrap_or(test).trim();
    let listed = commands.iter().any(|c| {
        test.strip_prefix(c.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    });
    if !listed || !is_alone(test) {
        return None;
    }
    let dir = Path::new(dir);
    if dir.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let place = places.iter().find(|p| dir.starts_with(&p.path))?;
    Some(&place.repo)
}

/// `cd <dir> && <rest>`
fn split_cd(command: &str) -> Option<(&str, &str)> {
    let rest = command.strip_prefix("cd ")?.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let (dir, rest) = match quote {
        Some(quote) => rest[1..].split_once(quote)?,
        None => rest.split_once(' ')?,
    };
    Some((dir, rest.trim_start().strip_prefix("&&")?.trim_start()))
}

/// Whether a shell would run nothing else and hide nothing: outside quotes no
/// character that joins commands or redirects.
fn is_alone(command: &str) -> bool {
    let mut quote = None;
    let mut chars = command.chars();
    let mut word_begins = true;
    while let Some(c) = chars.next() {
        // Elsewhere it is a character, as in `TestA/empty#01`.
        let comment = c == '#' && word_begins;
        word_begins = c.is_whitespace();
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => _ = chars.next(),
            // They run a command in double quotes too.
            (_, '`' | '$') => return false,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '\n') => return false,
            (None, _) if comment => return false,
            (None, _) => {}
        }
    }
    quote.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::result::{PointCheck, TestPoint, WantedRepo};

    fn places() -> Vec<Place> {
        ["api", "my web"]
            .map(|repo| Place {
                repo: repo.into(),
                path: Path::new("/w/K-1").join(repo),
                start: "abc".into(),
            })
            .to_vec()
    }

    fn commands() -> Vec<String> {
        ["go test", "npm test"].map(String::from).to_vec()
    }

    #[test]
    fn only_a_command_whose_exit_code_tells_counts() {
        let places = places();
        let repo = |command: &str| test_run(command, &places, &commands());
        for command in [
            "cd /w/K-1/api && go test ./...",
            "cd /w/K-1/api/ && go test ./... 2>&1",
            "cd /w/K-1/api/inner && go test",
            "cd \"/w/K-1/api\" &&  go test -run 'TestA|TestB' ./...",
            r#"cd /w/K-1/api && go test -run "^(TestA|TestB)" ./..."#,
            r"cd /w/K-1/api && go test -run TestA\|TestB ./...",
            "cd /w/K-1/api && go test -run TestA/empty#01 ./...",
        ] {
            assert_eq!(repo(command), Some("api"), "{command}");
        }
        assert_eq!(repo("cd '/w/K-1/my web' && npm test"), Some("my web"));
        for command in [
            "go test ./...",
            "cd /w/K-1/api; go test ./...",
            "cd /w/K-1/api && go test ./... | tail",
            "cd /w/K-1/api && go test ./... || true",
            "cd /w/K-1/api && go test ./...; echo done",
            "cd /w/K-1/api && go test ./... &",
            "cd /w/K-1/api && go test ./...\ntrue",
            "cd /w/K-1/api && go test ./... > out",
            "cd /w/K-1/api && go test \"$(true)\"",
            "cd /w/K-1/api && go test 'open",
            "cd /w/K-1/api && go test # all",
            "cd /w/K-1/api && go testing",
            "cd /w/K-1/api && go vet ./...",
            "cd /w/K-1/api && echo go test",
            "cd /w/K-1/api-old && go test",
            "cd /w/K-1/api/../other && go test",
            "cd /elsewhere && go test",
            "cd",
            "",
        ] {
            assert_eq!(repo(command), None, "{command}");
        }
    }

    fn plan() -> TestPlan {
        let point = |id, repo: &str| TestPoint {
            id,
            repo: repo.into(),
            check: "c".into(),
            why: String::new(),
        };
        TestPlan {
            points: vec![point(1, "api"), point(2, "api")],
            text: String::new(),
        }
    }

    fn check(verdicts: &[(u32, Verdict)]) -> TestCheck {
        let point = |&(id, verdict): &(u32, Verdict)| PointCheck {
            id,
            verdict,
            test: "TestA".into(),
            note: String::new(),
            repo: String::new(),
            check: String::new(),
        };
        TestCheck {
            points: verdicts.iter().map(point).collect(),
            failures: Vec::new(),
        }
    }

    fn ran(command: &str, ok: bool) -> Ran {
        Ran {
            command: format!("cd /w/K-1/{command}"),
            ok,
        }
    }

    #[test]
    fn a_check_has_to_be_whole_and_proven() {
        use Verdict::{Failed, Missing, Passed};
        let fault = |check: &TestCheck, ran: &[Ran]| {
            check_fault(check, &plan(), ran, &places(), &commands()).unwrap_or_default()
        };
        let all = "api && go test ./...";
        let good = check(&[(1, Passed), (2, Passed)]);
        assert_eq!(fault(&good, &[ran(all, true)]), "");
        for (check, ran, why) in [
            (check(&[(1, Passed)]), vec![ran(all, true)], "2 has no"),
            (
                check(&[(1, Passed), (2, Passed), (1, Failed)]),
                vec![ran(all, true)],
                "1 has two",
            ),
            (check(&[(3, Passed)]), vec![], "no point 3"),
            (good.clone(), vec![], "ran in api"),
            (
                good.clone(),
                vec![ran("my web && npm test", true)],
                "ran in api",
            ),
            (good.clone(), vec![ran(all, false)], "failed, but no point"),
            (
                check(&[(1, Passed), (2, Missing)]),
                vec![ran(all, false)],
                "failed, but no point",
            ),
        ] {
            let fault = fault(&check, &ran);
            assert!(fault.contains(why), "{why}: {fault}");
        }
        let failed = [ran(all, false)];
        assert_eq!(fault(&check(&[(1, Passed), (2, Failed)]), &failed), "");
        let mut other = good.clone();
        other.failures.push("TestOld".into());
        assert_eq!(fault(&other, &failed), "");
        assert_eq!(fault(&check(&[(1, Missing), (2, Missing)]), &[]), "");
        let mut nameless = good;
        nameless.points[1].test = " ".into();
        assert!(fault(&nameless, &[ran(all, true)]).contains("does not name"));
    }

    #[test]
    fn a_plan_is_about_what_the_solution_changes() {
        let solution = |repo: &str| Solution {
            text: String::new(),
            repos: vec![WantedRepo {
                name: repo.into(),
                why: String::new(),
            }],
            questions: Vec::new(),
            decisions: Some(Vec::new()),
            parts: Vec::new(),
        };
        assert_eq!(plan_fault(&plan(), &solution("api")), None);
        let fault = plan_fault(&plan(), &solution("web")).unwrap();
        assert!(fault.contains("`api`") && fault.contains("only: web"));
    }

    #[test]
    fn a_command_that_does_not_count_is_named() {
        let run = |command: &str, ok| Ran {
            command: command.into(),
            ok,
        };
        let check = check(&[(1, Verdict::Passed), (2, Verdict::Passed)]);
        let quoted = "cd /w/K-1/api && go test -run \"^TestA$\"";
        let fault = check_fault(
            &check,
            &plan(),
            &[run(quoted, true)],
            &places(),
            &commands(),
        );
        let fault = fault.unwrap();
        assert!(fault.contains(quoted) && fault.contains(COUNTS), "{fault}");
        let single = "cd /w/K-1/api && go test -run '^TestA$'";
        assert_eq!(test_run(single, &places(), &commands()), Some("api"));
    }

    #[test]
    fn the_last_run_of_each_test_command_is_kept() {
        let mut kept = Vec::new();
        for (command, ok) in [
            ("api && go test", false),
            ("api && git log", true),
            ("api && npm test", true),
            ("api && go test", true),
        ] {
            note(&mut kept, &ran(command, ok), &commands());
        }
        assert_eq!(
            kept,
            [ran("api && npm test", true), ran("api && go test", true)]
        );
    }
}
