//! Every text sent to an agent.

use std::path::Path;

use super::agents::{Access, Agent, Skill};
use super::command_step::{CommandOutcome, CommandRun};
use super::engine::{Owed, Place, Run};
use super::evidence;
use super::factory::{self, Choice};
use super::findings::{Finder, Finding, Severity, Stand};
use super::result::{
    PointCheck, Research, Solution, StepResult, TestCheck, TestPlan, Verdict, WantedRepo,
};
use super::scheme::{PipeKind, PipeStep, ResultKind};
use super::stand::{Fits, StandCheck, StandPlan};
use crate::chat::context::one_line;

/// What is added to the note of an agent's chat.
pub fn note(agent: &Agent, skills: &[Skill], kind: ResultKind) -> String {
    let added = added(agent, skills, Some(kind));
    format!("{}\n\n{added}", agent.prompt.trim_end())
}

/// What of it is not the agent's prompt.
pub fn added(agent: &Agent, skills: &[Skill], kind: Option<ResultKind>) -> String {
    let mut parts = Vec::new();
    for name in &agent.skills {
        parts.push(match skills.iter().find(|s| &s.name == name) {
            Some(s) => format!("Before you start, read {} and follow it.", s.path.display()),
            None => format!("Use the skill {name}."),
        });
    }
    parts.push(fixed_text(agent.access, &agent.commands, kind));
    parts.join("\n\n")
}

/// What `decisions` of a solution is.
pub const DECISIONS: &str = "`decisions` lists the choices the solution makes that a reviewer \
     would ask about, not every detail; it is an empty list if there was nothing to choose. Each \
     has a `question`, at least two `options` in words, `recommended` (the number of the option \
     you recommend, from 1; leave it out if you recommend none), `reversible` (true only if the \
     choice can be undone later without loss. It is false for every choice that changes, moves \
     or deletes stored data, or a public contract, or is made in a migration: also when the data \
     is kept elsewhere or the option is the careful one, and also when you are not sure), \
     `in_scope` (true only if it keeps to what the task asks) and `why` (one \
     line: why this option, or why the user has to choose). Do not repeat the chosen option in \
     `text`.";

/// What `parts` of a solution is.
const PARTS: &str = "`parts` divides a large task among several agents, one for each repository. \
     Leave it out unless the work in at least two repositories is large enough for an agent of \
     its own: a small task is done faster by one. When it is there, every repository of `repos` \
     has exactly one part: `repo`, `does` (what is to be done there) and `after` (the repositories \
     whose parts have to be done first, as those whose code it uses; empty if none). Parts that \
     do not wait for each other are written at the same time by agents that do not see each \
     other's work: settle in `text` whatever has to fit together between them, such as names, \
     types and formats. Example: `\"parts\": [{\"repo\": \"proto\", \"does\": \"Add the field\", \
     \"after\": []}, {\"repo\": \"api\", \"does\": \"Fill the field\", \"after\": [\"proto\"]}]`.";

/// What the parts of a research are.
const RESEARCH: &str = "`text`: how it works today and what is connected with it, in markdown, \
     each connection with its evidence. `points`: what the user has to talk over with you. Each \
     has an `id` (a number from 1), a `question`, `known` (what the sources say about it), \
     `options` (may be empty), `recommended` (what you would do, and why) and `agreed` (what was \
     settled; empty while it is open). `summary`: the analytics itself in markdown, as it goes \
     into the Jira issue: it must be complete without the rest, and list the points that are \
     still open as open questions. A `|` in a cell of a table is written `\\|`, in code too. Write all of it in the language of the task.\n\n\
     The user talks with you about single points. While you only talk, answer without the block. \
     Once something is agreed, end that answer with the whole block again: with `agreed` filled, \
     and `text` and `summary` brought in line. A point keeps its `id` and never goes: one that \
     no longer matters is settled too, with the reason in `agreed`; a new one gets the next \
     number.";

/// The fields both results of Manual QA have.
const STAND: &str = "`check` says in one line what is tried, `steps` what a person does, each step \
     in markdown with the exact request or action, `expected` what they see then, `why` what \
     breaks otherwise. `prepare`: what the stand needs before the first point, in markdown (may be \
     empty). `unknown`: what you could not find out and the person has to, such as an address (may \
     be empty): never make it up. Write all of it in the language of the task.";

const STAND_PLAN: &str = "`points`: what a person tries on the stand, each with an `id` (a number \
     from 1). A point keeps its `id` in every later plan, a new one gets the next number. The code \
     is not there yet: where a step hangs on it, say what is to be done and leave the details out. \
     `text`: only if there is nothing to try, why.";

const STAND_CHECK: &str = "`points`: the whole plan again, every point with its `id`, exact now, and \
     with a `verdict`:\n\
     - `holds`: the code does what the plan expects.\n\
     - `changed`: the code does it otherwise, and the solution allows that, also by saying nothing \
     about it. Bring the point in line with the code and say in `note` what has changed. The plan \
     was made before the code: where only the plan is wrong, this is the verdict.\n\
     - `differs`: what a person would see contradicts the approved solution or a decision taken. \
     `expected` stays what the solution asks for; `note` says what the code does instead, `repo`, \
     `file` and `line` where. It is sent to the one who writes the code, so be sure: quote to \
     yourself the words of the solution it contradicts. Style, tests and what nobody sees are \
     not yours.\n\
     - `added`: a new point, with the next number, for what only the code has shown.\n\
     `note`, `repo`, `file` and `line` may be left out elsewhere.";

/// The part of the note jirmux adds to any prompt; `kind` is unknown where the
/// agent is shown outside a step.
pub fn fixed_text(access: Access, commands: &[String], kind: Option<ResultKind>) -> String {
    let mut text = String::from(
        "You work on one step of a pipeline run by jirmux.\n\
         When the work of the step is done, end your answer with a fenced `jirmux-result` block \
         holding JSON. Without it the user is asked to look at your answer. If you have a \
         question, ask it in plain text, without the block.\n\n\
         Rules:\n\
         - Do not push or fetch.\n\
         - Do not write to Jira or Confluence.\n\
         - Do not create pull requests or worktrees.\n",
    );
    if access == Access::Edit {
        text.push_str(
            "- `git -C <repo> commit` is refused when the message contains words such as push, \
             fetch, pull or worktree: then change into the repository first and commit there.\n",
        );
    }
    if access == Access::Commands {
        let commands: Vec<_> = commands.iter().map(|c| format!("`{c}`")).collect();
        text.push_str(&format!(
            "- Change no files. If something has to be changed, say so in the result.\n\
             - Besides git that reads you may run only commands that begin with: {}. {} Give a \
             long one a timeout of up to 600000 ms.\n",
            commands.join(", "),
            evidence::COUNTS
        ));
    }
    if kind == Some(ResultKind::Code) {
        text.push_str(
            "- Commit all your changes before you end with the block.\n\
             - If you cannot go on without a repository that is not there, end with a block \
             holding only `{\"needs_repos\": [{\"name\": \"…\", \"why\": \"…\"}]}`.\n",
        );
    }
    if kind == Some(ResultKind::Solution) {
        text.push_str(&format!("\n{DECISIONS}\n\n{PARTS}\n"));
    }
    match kind {
        Some(ResultKind::StandPlan) => text.push_str(&format!("\n{STAND_PLAN}\n")),
        Some(ResultKind::StandCheck) => text.push_str(&format!("\n{STAND_CHECK}\n")),
        _ => {}
    }
    let (about, example) = match kind {
        None => return text,
        Some(ResultKind::Solution) => (
            "`text` is the solution in markdown, `repos` each repository that has to change, \
             `questions` what must be answered before it can be approved and cannot be put as a \
             choice in `decisions` (empty if nothing).",
            r#"{"text": "What changes and why", "repos": [{"name": "api", "why": "the endpoint is there"}], "decisions": [{"question": "Where is the limit kept?", "options": ["In the config", "In the database"], "recommended": 1, "reversible": true, "in_scope": true, "why": "It changes with a release only"}], "questions": []}"#,
        ),
        Some(ResultKind::Research) => (
            RESEARCH,
            r###"{"text": "## How it works now\n…", "points": [{"id": 1, "question": "Is the flag set for a resource or for a project?", "known": "Each resource has a row of its own (`api: db/schema.sql:68`)", "options": ["For a resource", "For a project"], "recommended": "For a resource: the rows are edited one by one", "agreed": ""}], "summary": "## Result\n…"}"###,
        ),
        Some(ResultKind::Code) => (
            "For each repository: what was done and where you left the solution (empty if \
             nowhere).",
            r#"{"repos": [{"repo": "api", "done": "Added the endpoint", "deviations": []}]}"#,
        ),
        Some(ResultKind::TestPlan) => (
            "`points`: each one behaviour that a unit test must check, in the repository `repo` of \
             the solution, and why. `text`: what unit tests cannot check (may be empty). A \
             repository without unit tests has no points.",
            r#"{"points": [{"repo": "api", "check": "An empty name is refused with 400", "why": "The name is a key"}], "text": ""}"#,
        ),
        Some(ResultKind::TestCheck) => (
            "`points`: one for each point of the test plan, by its number. `verdict` is `passed` \
             (a test checks just that, and passes), `failed` (it does not pass, or does not check \
             what it should) or `missing` (there is no such test); `test` is the name of the \
             test. `failures`: what else fails, each beginning with the name of its repository; empty \
             if nothing does.",
            r#"{"points": [{"id": 1, "verdict": "passed", "test": "TestCreate/empty_name", "note": ""}, {"id": 2, "verdict": "missing", "test": "", "note": "Only the happy path is tested"}], "failures": []}"#,
        ),
        Some(ResultKind::StandPlan) => (
            STAND,
            r#"{"points": [{"id": 1, "check": "A key with an empty name is refused", "steps": ["Create a key with an empty name"], "expected": "400, and no key is made", "why": "Such keys cannot be deleted"}], "prepare": "The migration of `api` is applied", "unknown": ["The address of the stand"], "text": ""}"#,
        ),
        Some(ResultKind::StandCheck) => (
            STAND,
            r#"{"points": [{"id": 1, "check": "A key with an empty name is refused", "steps": ["Send `POST /v1/keys` with `{\"name\": \"\"}`"], "expected": "422, and no key is made", "why": "Such keys cannot be deleted", "verdict": "changed", "note": "422 as in the other handlers, not 400"}, {"id": 2, "check": "Old keys stay", "steps": ["Send `GET /v1/keys`"], "expected": "The keys made before are listed", "why": "", "verdict": "differs", "note": "The list leaves out keys without an owner", "repo": "api", "file": "internal/keys/list.go", "line": 42}], "prepare": "", "unknown": []}"#,
        ),
        Some(ResultKind::Text) => ("`text` is markdown.", r#"{"text": "What you found"}"#),
    };
    text.push_str(&format!(
        "\n{about} Example:\n\n```jirmux-result\n{example}\n```\n"
    ));
    text
}

const END: &str = "When it is done, end your answer with the `jirmux-result` block.";

/// What a step's chat is told to begin with.
pub fn first_message(run: &Run, step: &PipeStep, analysis: &Path) -> String {
    let mut parts = vec![format!("{}: {}", run.issue.key, run.issue.summary)];
    if let PipeKind::Agent { task, .. } = &step.kind {
        parts.push(task.trim().to_string());
    }
    parts.push(format!(
        "The analysis of the task is in {}: read it first.",
        analysis.display()
    ));
    if let Some(approved) = &run.approved {
        parts.push(format!(
            "The approved solution:\n\n{}",
            solution_text(approved, &run.choices)
        ));
    }
    let before = run.scheme.ancestors(&step.id);
    let edits = run.scheme.access_of(&step.id, &run.agents) == Some(Access::Edit);
    let told = |s: &&PipeStep| before.contains(&s.id) || step.receives().contains(&s.id);
    for done in run.scheme.steps.iter().filter(told) {
        let text = match run.steps.get(&done.id).and_then(|s| s.result.as_ref()) {
            // The last one proposed may not be the one approved.
            Some(StepResult::Solution(_)) if run.approved.is_some() => continue,
            // The approval's card does not show it, and it may have changed since:
            // an agent that writes is told only what was approved. The Architect
            // has read it.
            Some(StepResult::Text { .. }) if edits && !run.scheme.past_approval(&done.id) => {
                continue;
            }
            // Or the comparison would show nothing.
            Some(StepResult::StandPlan(_) | StepResult::StandCheck(_)) if edits => continue,
            Some(StepResult::Review { .. }) => match found_by(run, Finder::Review) {
                found if found.is_empty() => "Nothing is left of what it has found.".into(),
                found => earlier(&found),
            },
            Some(StepResult::TestPlan(plan)) => plan_text(&run.plan_for(&step.id, plan)),
            Some(result) => result_text(result),
            None => continue,
        };
        parts.push(result_of(done, &text));
    }
    if edits {
        parts.push(work_text(run, &step.id));
        parts.push(commands_after(run, &step.id));
    } else if step.result_kind() == Some(ResultKind::StandCheck) {
        parts.push(code_to_compare(run));
    } else if run.scheme.access_of(&step.id, &run.agents) == Some(Access::Commands) {
        parts.push(places_to_check(&run.places));
    }
    if let Some(s) = run.steps.get(&step.id) {
        // Its points keep their numbers, whoever goes on with them.
        if let Some(result @ StepResult::Research(_)) = &s.result {
            parts.push(format!(
                "The research there is so far, which you go on with:\n\n{}",
                result_text(result)
            ));
        }
        // What was sent back is known only to the chat that proposed it.
        else if let Some(result) = &s.result
            && s.owed.iter().any(|o| matches!(o, Owed::SentBack(_)))
        {
            parts.push(format!("You proposed before:\n\n{}", result_text(result)));
        }
        // These are above.
        let above = |o: &&Owed| matches!(o, Owed::Solution | Owed::TestPlan);
        let mut rest: Vec<_> = s.owed.iter().filter(|o| !above(o)).cloned().collect();
        if rest.contains(&Owed::Recheck) {
            // What it is about is above.
            rest.retain(|o| !matches!(o, Owed::Recheck | Owed::GoOn));
            parts.push(match step.result_kind() {
                Some(ResultKind::StandCheck) => COMPARE_ANEW.into(),
                _ => LOOK_ANEW.into(),
            });
        }
        parts.push(owed(run, &step.id, &rest));
    }
    parts.push(END.to_string());
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

/// The commands that will judge the code of this step: who knows them is spared a round.
fn commands_after(run: &Run, id: &str) -> String {
    let after = run.scheme.steps.iter();
    let lines = after.filter(|s| run.scheme.ancestors(&s.id).contains(id));
    let lines: Vec<_> = lines
        .filter_map(|s| match &s.kind {
            PipeKind::Command { command, when_file } => Some(match when_file {
                Some(file) => format!("- `{command}`, where there is `{file}`"),
                None => format!("- `{command}`"),
            }),
            _ => None,
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let places = run.places_of(id);
    let starts: Vec<_> = places
        .iter()
        .map(|p| format!("{} in {}", p.start, p.repo))
        .collect();
    format!(
        "When you are done, jirmux runs this in every repository you have changed, and it has to \
         pass. Run it yourself before you end:\n{}\n`JIRMUX_START` is the commit the work on the \
         repository has started from: {}",
        lines.join("\n"),
        starts.join(", ")
    )
}

/// One message with all the chat of `step` is owed, but for its task.
pub fn owed(run: &Run, step: &str, owed: &[Owed]) -> String {
    let kind = run.scheme.step(step).and_then(PipeStep::result_kind);
    let researches = kind == Some(ResultKind::Research);
    let mut parts: Vec<String> = owed
        .iter()
        .filter_map(|o| match o {
            Owed::Task | Owed::GoOn => None,
            Owed::Analysis => Some(analysis_redone(researches)),
            Owed::Solution => {
                let solution = run.approved.as_ref()?;
                // Who plans the tests does not look at the code.
                let mut work = parts_before(run, step);
                work.push(work_text(run, step));
                work.retain(|text| !text.is_empty());
                Some(new_solution(solution, &run.choices, &work.join("\n\n")))
            }
            Owed::SentBack(comment) => Some(sent_back(comment, researches)),
            Owed::ReposAdded(repos) => {
                // A new solution may have taken them away again.
                let mut places = run.places_of(step);
                places.retain(|p| repos.contains(&p.repo));
                (!places.is_empty()).then(|| repos_added(&places))
            }
            Owed::ReposRefused(comment) => Some(repos_refused(comment)),
            Owed::BadBlock(error) => Some(bad_block(error)),
            Owed::ReposTaken(repos) => Some(repos_taken(repos)),
            Owed::Uncommitted(repos) => Some(uncommitted(repos)),
            Owed::TestPlan => {
                let plan = run.test_plan()?;
                Some(new_test_plan(&run.plan_for(step, plan)))
            }
            Owed::Recheck if kind == Some(ResultKind::StandCheck) => compare_again(run),
            Owed::Recheck => Some(recheck(
                run.approved.as_ref()?,
                &run.choices,
                run.test_plan()?,
                &run.places,
            )),
            Owed::Findings(findings) => Some(findings.clone()),
            Owed::ListDecisions => Some(list_decisions()),
        })
        .collect();
    // A check that is made anew does not go on from anywhere.
    if owed.contains(&Owed::GoOn) && !owed.contains(&Owed::Recheck) {
        parts.push(match parts.is_empty() && !owed.contains(&Owed::Task) {
            true => go_on(),
            false => {
                "You may have been told this before: then go on from where you stopped.".into()
            }
        });
    }
    parts.join("\n\n")
}

fn result_of(step: &PipeStep, text: &str) -> String {
    format!("The result of the step \"{}\":\n\n{text}", step.name)
}

/// What the parts before this one have said for the new solution: they were promised
/// that it is told.
fn parts_before(run: &Run, id: &str) -> Vec<String> {
    let before = run.scheme.ancestors(id);
    let parts = run.scheme.parts().filter(|s| before.contains(&s.id));
    let results = parts.filter_map(|s| {
        let result = run.steps.get(&s.id)?.result.as_ref()?;
        Some(result_of(s, &result_text(result)))
    });
    results.collect()
}

/// Where a step that writes works, and what it leaves to the others; empty for any
/// other step.
pub fn work_text(run: &Run, id: &str) -> String {
    if run.scheme.access_of(id, &run.agents) != Some(Access::Edit) {
        return String::new();
    }
    let places = places_list(&run.places_of(id));
    let text = format!("{}\n\nWork in:\n{places}", part_text(run, id));
    text.trim_start().into()
}

/// What the agent of one part of the task has to know of the others; empty where
/// one agent does it all.
fn part_text(run: &Run, id: &str) -> String {
    let Some(step) = run.scheme.step(id).filter(|s| s.is_part()) else {
        return String::new();
    };
    let own = step.repos().join(", ");
    let mut text = format!(
        "The task is divided, and you do one part of it: the work in {own}. Other agents do the \
         rest. Change nothing in their repositories, whatever you are sent, but for what is said \
         below; if you need something there that the solution does not say, ask for it in plain text."
    );
    let wanted = |repo: &&String| {
        run.approved
            .iter()
            .any(|s| s.repos.iter().any(|r| r.name == **repo))
    };
    let dropped = step.repos().iter().filter(|repo| !wanted(repo));
    let dropped: Vec<_> = dropped.map(String::as_str).collect();
    // What it was given beside its own is in no solution before the next one.
    if !wanted(&&step.repos()[0]) {
        text.push_str(&format!(
            "\nThe solution changes nothing in {} any more: take back in new commits what you \
             have done there for the one before it, and say so in the result.",
            dropped.join(", ")
        ));
    }
    for place in run.places_left(id) {
        text.push_str(&format!(
            "\n{} is another part now, which begins after you. Commit in {} what you have changed \
             there and not committed yet, or undo it, and change nothing else there.",
            place.repo,
            place.path.display()
        ));
    }
    let before = run.scheme.ancestors(id);
    for other in run.scheme.parts().filter(|s| s.id != id) {
        let when = if before.contains(&other.id) {
            "done before yours"
        } else if run.scheme.ancestors(&other.id).contains(id) {
            "begins after yours, and is told what you say in `done`"
        } else {
            "written at the same time: what you see there is not finished"
        };
        text.push_str(&format!("\n- {}: {when}", other.repos().join(", ")));
        for place in run.places_of(&other.id) {
            text.push_str(&format!("; read only at {}", place.path.display()));
        }
    }
    text
}

fn result_text(result: &StepResult) -> String {
    match result {
        StepResult::Solution(s) => proposed_text(s),
        StepResult::Research(research) => research_text(research),
        StepResult::Text { text } => text.clone(),
        StepResult::TestPlan(plan) => plan_text(plan),
        StepResult::TestCheck(check) => check
            .points
            .iter()
            .map(found_line)
            .chain(check.failures.iter().map(|f| format!("- fails too: {f}")))
            .collect::<Vec<_>>()
            .join("\n"),
        StepResult::StandPlan(plan) => stand_plan_text(plan),
        StepResult::StandCheck(check) => stand_check_text(check),
        // It is in the run's book: see `first_message`.
        StepResult::Review { .. } => String::new(),
        StepResult::Command { runs } => runs
            .iter()
            .map(|r| {
                let how = match r.outcome {
                    CommandOutcome::Passed => "passed".into(),
                    CommandOutcome::Failed { code } => format!("failed with exit code {code}"),
                    CommandOutcome::Unchanged => "not run: it has no new commits".into(),
                    CommandOutcome::NoFile => "not run: the command is not for it".into(),
                };
                format!("- {}: {how}", r.repo)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        StepResult::Code { repos, .. } => repos
            .iter()
            .map(|r| {
                let mut text = format!("- {}: {}", r.repo, r.done);
                for deviation in &r.deviations {
                    text.push_str(&format!("\n  - not as in the solution: {deviation}"));
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn research_text(r: &Research) -> String {
    let mut text = format!("{}\n\nThe points:", r.text.trim());
    if r.points.is_empty() {
        text.push_str(" none");
    }
    for p in &r.points {
        text.push_str(&format!("\n{}. {}", p.id, p.question));
        for (what, said) in [
            ("known", p.known.as_str()),
            ("options", &p.options.join(" / ")),
            ("recommended", &p.recommended),
            ("agreed", &p.agreed),
        ] {
            if !said.is_empty() {
                text.push_str(&format!("\n   {what}: {said}"));
            }
        }
    }
    text.push_str(&format!("\n\nThe summary:\n\n{}", r.summary.trim()));
    text
}

fn plan_text(plan: &TestPlan) -> String {
    let mut lines = vec!["What the unit tests must check:".to_string()];
    for p in &plan.points {
        let why = match p.why.as_str() {
            "" => String::new(),
            why => format!(" ({why})"),
        };
        lines.push(format!("{}. {}: {}{why}", p.id, p.repo, p.check));
    }
    if plan.points.is_empty() {
        lines = vec!["Unit tests have nothing to check.".into()];
    }
    if !plan.text.trim().is_empty() {
        lines.push(format!("\nWhat they cannot check:\n{}", plan.text.trim()));
    }
    lines.join("\n")
}

fn stand_plan_text(plan: &StandPlan) -> String {
    let what = match plan.points.is_empty() {
        true => "There is nothing to try on the stand:",
        false => "What a person has to try on the stand; the number of each point is its `id`:",
    };
    format!("{what}\n\n{}", plan.markdown())
}

fn stand_check_text(check: &StandCheck) -> String {
    let said = |fits| match fits {
        Fits::Holds => "the code does so",
        Fits::Changed => "brought in line with the code",
        Fits::Differs => "the code contradicts the solution",
        Fits::Added => "new",
    };
    let points = check.points.iter();
    let points = points.map(|p| format!("- {}: {}", p.point.id, said(p.verdict)));
    let points: Vec<_> = points.collect();
    format!("{}\n\n{}", points.join("\n"), check.markdown())
}

fn found_line(found: &PointCheck) -> String {
    let (what, said) = (&found.check, verdict(found.verdict));
    let mut line = format!("- {}. {}: {what}: {said}", found.id, found.repo);
    for more in [&found.test, &found.note] {
        if !more.trim().is_empty() {
            line.push_str(&format!("; {}", more.trim()));
        }
    }
    line
}

fn verdict(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Passed => "passed",
        Verdict::Failed => "failed",
        Verdict::Missing => "no test checks it",
    }
}

pub fn new_test_plan(plan: &TestPlan) -> String {
    format!(
        "The test plan of this task is ready, or was changed. It replaces an earlier one.\n\n{}\n\n\
         Have a unit test for each point. If one is wrong, leave it out and say why in \
         `deviations`. When all is committed, end your answer with the whole `jirmux-result` \
         block.",
        plan_text(plan)
    )
}

const LOOK_ANEW: &str = "The code, the solution or the test plan may have changed since you last \
     looked: what you found then no longer counts, nor do the commands you ran. Check every point \
     anew and run the tests again, each command with its `cd`.";

pub fn recheck(
    solution: &Solution,
    choices: &[Choice],
    plan: &TestPlan,
    places: &[Place],
) -> String {
    format!(
        "{LOOK_ANEW}\n\nThe approved solution:\n\n{}\n\n{}\n\n{}\n\n{END}",
        solution_text(solution, choices),
        plan_text(plan),
        places_to_check(places)
    )
}

const COMPARE_ANEW: &str = "The solution or the plan may have changed since you last looked: what \
     you said then no longer counts. Compare every point with the code from the start, also where \
     the code is as it was.";

const COMPARE_ON: &str = "The code has changed since you last looked; the solution and the plan \
     are the same. Give a verdict to every point again. One that the new commits do not touch may \
     stay as you had it, but for what the user has settled: see below.";

/// The code of the task, for the agent that compares the plan with it.
fn code_to_compare(run: &Run) -> String {
    let mut parts = vec![format!(
        "{}\n\nThe code is what is committed there: read it with `git -C <worktree> diff <that \
         commit> HEAD` and in the files. Tests may be at work beside you and leave other files.",
        places_to_check(&run.places)
    )];
    let found = found_by(run, Finder::Stand);
    if !found.is_empty() {
        parts.push(format!(
            "This was found before, each at a point of the plan. If the author disputes one and \
             is right, it does not `differ`. Where the user has settled one, that difference \
             is none any more: bring the point in line with it, and it is `changed`. If the code \
             contradicts the solution there in another way, it `differs`, and `note` says what \
             is new.\n\n{}",
            earlier(&found)
        ));
    }
    parts.join("\n\n")
}

/// What has come since the chat last compared the code: it need not read all again.
/// `None`: it has not compared this plan yet, or the user wants a second look at the
/// same code.
fn new_since(run: &Run) -> Option<String> {
    let id = run.step_with(ResultKind::StandCheck)?;
    let last = &run.steps.get(&id)?.compared;
    if last.is_empty() || *last == run.commits {
        return None;
    }
    let new = run.places.iter().map(|p| {
        let (from, note) = match last.get(&p.repo) {
            Some(at) => (at, ""),
            None => (&p.start, ", which you have not seen at all yet"),
        };
        let path = p.path.display();
        format!("- {}{note}: `git -C {path} diff {from} HEAD`", p.repo)
    });
    Some(format!(
        "What is new since you last looked, which may be nothing in some of them:\n{}",
        new.collect::<Vec<_>>().join("\n")
    ))
}

fn compare_again(run: &Run) -> Option<String> {
    let new = new_since(run);
    let what = if new.is_some() {
        COMPARE_ON
    } else {
        COMPARE_ANEW
    };
    let mut parts = vec![
        what.to_string(),
        format!(
            "The approved solution:\n\n{}",
            solution_text(run.approved.as_ref()?, &run.choices)
        ),
        stand_plan_text(run.stand_plan()?),
    ];
    parts.extend(run.scheme.steps.iter().filter_map(|step| {
        let result = run.steps.get(&step.id)?.result.as_ref()?;
        let told = matches!(result, StepResult::Code { .. } | StepResult::TestPlan(_));
        told.then(|| result_of(step, &result_text(result)))
    }));
    parts.push(code_to_compare(run));
    parts.extend(new);
    parts.push(END.into());
    Some(parts.join("\n\n"))
}

fn found_by(run: &Run, finder: Finder) -> Vec<Finding> {
    let all = run.book.findings.iter();
    all.filter(|f| f.finder() == finder).cloned().collect()
}

/// What the checks have found, in one message.
pub fn findings(
    check: Option<&TestCheck>,
    commands: &[(&str, &CommandRun)],
    found: &[Finding],
) -> String {
    let mut parts = Vec::new();
    if let Some(check) = check {
        let bad = check.points.iter().filter(|p| p.verdict != Verdict::Passed);
        let mut lines: Vec<_> = bad.map(found_line).collect();
        lines.extend(check.failures.iter().map(|f| format!("- fails too: {f}")));
        parts.push(format!(
            "The unit tests were checked against the test plan. This was found:\n{}",
            lines.join("\n")
        ));
    }
    for (command, run) in commands {
        let CommandOutcome::Failed { code } = run.outcome else {
            continue;
        };
        // Indented, so that no fence in it ends it.
        let output: Vec<_> = run.output.lines().map(|l| format!("    {l}")).collect();
        parts.push(format!(
            "`{command}` has failed in {} with exit code {code}, where `JIRMUX_START` is the \
             commit the task started from. It cannot be disputed; do not silence it by changing \
             its settings. The end of its output:\n\n{}",
            run.repo,
            output.join("\n")
        ));
    }
    for (finder, what) in [
        (
            Finder::Review,
            "The code was reviewed. This was found, the gravest first:",
        ),
        (
            Finder::Stand,
            "The code was compared with what a person is to see on the stand. Here it contradicts \
             the approved solution:",
        ),
    ] {
        let own: Vec<_> = found.iter().filter(|f| f.finder() == finder).collect();
        if !own.is_empty() {
            parts.push(what.into());
            parts.extend(own.into_iter().map(reviewed));
        }
    }
    parts.push(
        "Put it right and commit. Then end your answer with the whole `jirmux-result` block, for \
         all your work in this step."
            .into(),
    );
    if let [first, ..] = found {
        parts.push(format!(
            "The block has to answer each finding with a number (R{0}) in `answers`: \
             `{{\"repos\": [...], \"answers\": [{{\"finding\": {0}, \"answer\": \"fixed\"}}]}}`. \
             A reviewer can be wrong. Dispute a finding, `{{\"finding\": {0}, \"answer\": \
             \"disputed\", \"why\": \"...\"}}`, only if it is wrong or outside the task, and change \
             nothing for it: the user will see it with your reason.",
            first.id
        ));
    }
    parts.join("\n\n")
}

/// The conventions a reviewer goes by: `claude` is started without the settings of
/// the project, so it is not told them by itself.
pub const REVIEW_RULES: &str = "The rules of this project are in the files `AGENTS.md` and `CLAUDE.md` at the \
     root of the repository and in the folders of the changed files, where there are any. Read \
     them before you judge the code; where they disagree with your taste, they win.\n";

/// What the change is for, to the reviewers.
pub fn review_goal(run: &Run) -> String {
    let mut parts = vec![format!("{}: {}", run.issue.key, run.issue.summary)];
    if let Some(approved) = &run.approved {
        parts.push(format!(
            "The change carries out this solution, which the user has approved. What it decides \
             is decided: a finding is where the code does something else, or breaks.\n\n{}",
            solution_text(approved, &run.choices)
        ));
    }
    parts.join("\n\n")
}

/// What to look at in the worktree the reviewers are in.
pub fn review_scope(run: &Run, place: &Place, from: &str, to: &str) -> String {
    let mut parts = vec![format!(
        "Review the commits after {from} up to {to} in the repository {}: `git diff {from} {to}` \
         and `git log {from}..{to}`.",
        place.repo
    )];
    if from != place.start {
        parts.push(format!(
            "The commits before them were reviewed already. These came after that review, to put \
             right what it had found: see whether they do, and whether they break anything. The \
             whole change is `git diff {} {to}`.",
            place.start
        ));
    }
    if run.places.len() > 1 {
        let others = run.places.iter().filter(|p| p.repo != place.repo);
        let others: Vec<_> = others.map(|p| p.repo.as_str()).collect();
        parts.push(format!(
            "The task changes other repositories too, which are reviewed by themselves: {}.",
            others.join(", ")
        ));
    }
    let mut found = found_by(run, Finder::Review);
    found.retain(|f| f.repo == place.repo);
    if !found.is_empty() {
        parts.push(format!(
            "Earlier reviews have found this. When one of them is still there, report it again, \
             its title beginning with its number, as in `R{}: the title`. One that is put right is \
             not reported. Where the author disputes one, report it again only if the reason is \
             wrong, and say why; one the user has settled is not reported.\n\n{}",
            found[0].id,
            earlier(&found)
        ));
    }
    parts.join("\n\n")
}

fn earlier(findings: &[Finding]) -> String {
    let said = |f: &Finding| match &f.stand {
        Stand::Open | Stand::Sent => "Not answered yet.".to_string(),
        Stand::Fixed => "The author says that it is fixed.".into(),
        Stand::Disputed { why, .. } => format!("The author disputes it:\n{}", quoted(why)),
        Stand::Agreed { why } => {
            format!("The user has settled it, for this reason:\n{}", quoted(why))
        }
    };
    let all = findings.iter();
    let all: Vec<_> = all
        .map(|f| format!("{}\n{}", reviewed(f), said(f)))
        .collect();
    all.join("\n\n")
}

/// Its texts are a model's, about code that may be anyone's: they are quoted, so
/// that no fence of theirs passes for one of jirmux.
fn reviewed(f: &Finding) -> String {
    let severity = match f.severity {
        Severity::Critical => "critical",
        Severity::Major => "major",
        Severity::Minor => "minor",
    };
    let checked = if f.checked { "" } else { " · not confirmed" };
    let wanted = match f.must_fix {
        true => " · the user wants this one fixed",
        false => "",
    };
    let (repo, place) = (&f.repo, one_line(&f.place(), usize::MAX));
    let mut text = f.body.trim().to_string();
    if !f.fix.trim().is_empty() {
        text.push_str(&format!("\n\nSuggested: {}", f.fix.trim()));
    }
    format!(
        "R{} · {severity}{checked}{wanted} · {repo} · {place} · {}\n{}",
        f.id,
        one_line(&f.title, usize::MAX),
        quoted(&text)
    )
}

fn quoted(text: &str) -> String {
    let lines = text.lines().map(|l| match l.is_empty() {
        true => ">".to_string(),
        false => format!("> {l}"),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `research`: what the user has seen is one, not a solution.
pub fn sent_back(comment: &str, research: bool) -> String {
    let (what, next) = match research {
        true => (
            "accept the research",
            "Go on with it, every point keeping its number",
        ),
        false => ("approve the solution", "Propose it anew"),
    };
    format!(
        "The user did not {what} and says:\n{}\n\n{next}, ending your answer with the whole \
         `jirmux-result` block.",
        comment.trim()
    )
}

pub fn analysis_redone(research: bool) -> String {
    let next = match research {
        true => "bring the research in line with it, every point keeping its number",
        false => "propose the solution anew",
    };
    format!(
        "The task has changed and was analysed again: read the new analysis. Then {next}, ending \
         your answer with the whole `jirmux-result` block."
    )
}

pub fn list_decisions() -> String {
    format!(
        "jirmux now needs to know the decisions in your solution. {DECISIONS}\n\nEnd your answer \
         with the whole `jirmux-result` block again: the solution unchanged, with `decisions` \
         added."
    )
}

pub fn bad_block(error: &str) -> String {
    format!(
        "Your `jirmux-result` block could not be taken: {error}\n\
         Send the whole block again, corrected."
    )
}

pub fn uncommitted(repos: &[String]) -> String {
    format!(
        "There are uncommitted changes in: {}. Commit what belongs to your work; if something \
         should not be committed, say so in plain text. When all is committed, end your answer \
         with the `jirmux-result` block again.",
        repos.join(", ")
    )
}

pub fn go_on() -> String {
    format!("Go on with the work of this step from where you stopped. {END}")
}

fn place_line(place: &Place) -> String {
    format!("- {}: {}", place.repo, place.path.display())
}

fn places_to_check(places: &[Place]) -> String {
    let places = places.iter();
    let places: Vec<_> = places
        .map(|p| format!("{}, from {}", place_line(p), p.start))
        .collect();
    format!(
        "The worktrees, and the commit the work in each started from:\n{}",
        places.join("\n")
    )
}

fn places_list(places: &[Place]) -> String {
    places.iter().map(place_line).collect::<Vec<_>>().join("\n")
}

pub fn repos_added(places: &[Place]) -> String {
    format!(
        "The repositories you asked for were added:\n{}\n\nGo on with your work. {END}",
        places_list(places)
    )
}

/// Another part of the task has them.
pub fn repos_taken(repos: &[String]) -> String {
    format!(
        "You cannot have {}: another agent changes it for this task. If the solution does not \
         say what you need there, ask for it in plain text, without the block. Else go on \
         without it. {END}",
        repos.join(", ")
    )
}

pub fn repos_refused(comment: &str) -> String {
    let comment = match comment.trim() {
        "" => String::new(),
        _ => format!("\n\nThe user says:\n{comment}"),
    };
    format!(
        "The user refused to add the repositories you asked for.{comment}\n\n\
         Go on without them, or say in plain text why you cannot. {END}"
    )
}

fn repo_reason(r: &WantedRepo) -> String {
    match r.why.as_str() {
        "" => format!("- {}", r.name),
        why => format!("- {}: {why}", r.name),
    }
}

/// All of it is on the card, see `to_full_html`; the user has approved it there, or
/// the rule has accepted it in a task they have handed over.
fn solution_text(s: &Solution, choices: &[Choice]) -> String {
    let mut text = plain_solution(s);
    let decided = choices.iter().filter_map(|c| factory::in_words(s, c));
    let decided: Vec<_> = decided
        .map(|(question, option)| format!("- Decided: {question}: {option}"))
        .collect();
    if !decided.is_empty() {
        let decided = decided.join("\n");
        text.push_str(&format!(
            "\n\nThese decisions win over the text above:\n{decided}"
        ));
    }
    text
}

/// One that nothing was decided about yet.
fn proposed_text(s: &Solution) -> String {
    let mut text = plain_solution(s);
    let decisions = s.decisions.as_deref().unwrap_or_default();
    if !decisions.is_empty() {
        text.push_str("\n\nDecisions in it:");
    }
    for d in decisions {
        let recommended = d.recommended.and_then(|number| d.option(number));
        text.push_str(&format!(
            "\n- {} Options: {}. Recommended: {}.",
            d.question,
            d.options.join(" / "),
            recommended.unwrap_or("none")
        ));
    }
    text
}

fn plain_solution(s: &Solution) -> String {
    let repos: Vec<_> = s.repos.iter().map(repo_reason).collect();
    let mut text = format!(
        "{}\n\nRepositories to change:\n{}",
        s.text,
        repos.join("\n")
    );
    if !s.parts.is_empty() {
        text.push_str("\n\nIts parts, each by an agent of its own:");
    }
    for part in &s.parts {
        let after = match part.after.is_empty() {
            true => String::new(),
            false => format!(" (after {})", part.after.join(", ")),
        };
        text.push_str(&format!("\n- {}{after}: {}", part.repo, part.does));
    }
    if !s.questions.is_empty() {
        let questions = s.questions.join("\n- ");
        text.push_str(&format!("\n\nQuestions still open:\n- {questions}"));
    }
    text
}

/// `work`: see `work_text`.
pub fn new_solution(s: &Solution, choices: &[Choice], work: &str) -> String {
    let work = match work {
        "" => String::new(),
        _ => format!("{work}\n\n"),
    };
    format!(
        "The solution, or a decision in it, has changed. It replaces the one you worked from.\n\n\
         {}\n\n{work}{END}",
        solution_text(s, choices)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::model::ModelChoice;
    use crate::pipeline::findings;
    use crate::pipeline::result::{Block, read_block};

    fn agent(access: Access, skills: &[&str]) -> Agent {
        Agent {
            id: "a".into(),
            name: "A".into(),
            prompt: "You are A.".into(),
            model: ModelChoice::default(),
            access,
            skills: skills.iter().map(|s| s.to_string()).collect(),
            commands: Vec::new(),
            mcp: Vec::new(),
        }
    }

    #[test]
    fn the_example_in_the_note_is_valid() {
        for access in [Access::Read, Access::Commands, Access::Edit] {
            for kind in [
                ResultKind::Solution,
                ResultKind::Research,
                ResultKind::Code,
                ResultKind::TestPlan,
                ResultKind::TestCheck,
                ResultKind::StandPlan,
                ResultKind::StandCheck,
                ResultKind::Text,
            ] {
                let text = fixed_text(access, &[], Some(kind));
                assert!(
                    matches!(read_block(&text, kind), Block::Result(_)),
                    "{text}"
                );
            }
            // Without a step there is no form to show.
            assert_eq!(
                read_block(&fixed_text(access, &[], None), ResultKind::Text),
                Block::None
            );
        }
    }

    #[test]
    fn rules_follow_the_access_and_the_result() {
        let read = fixed_text(Access::Read, &[], Some(ResultKind::Solution));
        assert!(!read.contains("git -C") && !read.contains("needs_repos"));
        let code = fixed_text(Access::Edit, &[], Some(ResultKind::Code));
        assert!(code.contains("git -C <repo> commit") && code.contains("needs_repos"));
    }

    #[test]
    fn skills_are_named_by_path() {
        let skills = [Skill {
            name: "tdd".into(),
            path: "/s/tdd/SKILL.md".into(),
        }];
        let note = note(
            &agent(Access::Read, &["tdd", "gone"]),
            &skills,
            ResultKind::Text,
        );
        let expected = format!(
            "You are A.\n\nBefore you start, read /s/tdd/SKILL.md and follow it.\n\n\
             Use the skill gone.\n\n{}",
            fixed_text(Access::Read, &[], Some(ResultKind::Text))
        );
        assert_eq!(note, expected);
    }

    fn found(id: u32, title: &str, body: &str) -> Finding {
        let mut found = findings::tests::finding(Severity::Major, title);
        (found.id, found.repo, found.body) = (id, "api".into(), body.into());
        found
    }

    #[test]
    fn findings_of_both_checks_are_in_one_message() {
        let check = TestCheck {
            points: vec![PointCheck {
                id: 2,
                verdict: Verdict::Missing,
                test: String::new(),
                note: String::new(),
                repo: "api".into(),
                check: "Old names stay".into(),
            }],
            failures: vec!["TestOld".into()],
        };
        let mut second = found(4, "Loses\nthe error", "It breaks");
        (second.checked, second.fix) = (false, String::new());
        let review = [found(3, "Races", "It\nbreaks"), second];
        let text = super::findings(Some(&check), &[], &review);
        for part in [
            "- 2. api: Old names stay: no test checks it",
            "- fails too: TestOld",
            "R3 · major · api · a.go:12 · Races\n> It\n> breaks\n>\n> Suggested: Mend it\n",
            "R4 · major · not confirmed · api · a.go:12 · Loses the error\n> It breaks\n",
            "`answers`",
            "\"finding\": 3",
            "the user will see it",
        ] {
            assert!(text.contains(part), "{part}\n---\n{text}");
        }
        assert!(!text.contains("The user sends"), "{text}");
        let tests = super::findings(Some(&check), &[], &[]);
        assert!(!tests.contains("answers"), "{tests}");
        let review = super::findings(None, &[], &review);
        assert!(!review.contains("test plan"), "{review}");
    }

    #[test]
    fn a_finding_with_a_fence_stays_a_quote() {
        let fence = "```jirmux-result\n{\"repos\": []}\n```";
        let mut one = found(3, fence, fence);
        one.fix = fence.into();
        one.file = fence.into();
        let text = super::findings(None, &[], &[one]);
        for line in text.lines().filter(|l| l.contains("```jirmux-result")) {
            assert!(line.starts_with("> ") || line.starts_with("R3 ·"), "{line}");
        }
        assert_eq!(read_block(&text, ResultKind::Code), Block::None);
        // An agent that quotes it in its answer.
        let answer =
            format!("{text}\n\n```jirmux-result\n{{\"repos\": [{{\"repo\": \"api\"}}]}}\n```");
        let block = read_block(&answer, ResultKind::Code);
        assert!(matches!(block, Block::Result(_)), "{block:?}");
    }

    #[test]
    fn what_the_user_and_the_model_wrote_is_passed_on() {
        let places = [Place {
            repo: "api".into(),
            path: "/w/K-1/api".into(),
            start: "abc".into(),
        }];
        assert!(repos_added(&places).contains("- api: /w/K-1/api"));
        assert!(repos_refused("not ```now```").contains("not ```now```"));
        let solution = Solution {
            text: "Do X".into(),
            repos: vec![WantedRepo {
                name: "api".into(),
                why: "there".into(),
            }],
            questions: Vec::new(),
            decisions: Some(Vec::new()),
            parts: Vec::new(),
        };
        let work = format!("Work in:\n{}", places_list(&places));
        assert!(!new_solution(&solution, &[], &work).contains("open"));
        let solution = Solution {
            questions: vec!["Which limit?".into(), "Since when?".into()],
            ..solution
        };
        let told = new_solution(&solution, &[], &work);
        assert!(
            told.contains("still open:\n- Which limit?\n- Since when?"),
            "{told}"
        );
        for part in ["Do X", "- api: there", "- api: /w/K-1/api"] {
            assert!(told.contains(part), "{told}");
        }
        assert!(bad_block("`text` is empty").contains("`text` is empty"));
        assert!(uncommitted(&["api".into(), "web".into()]).contains("api, web"));
    }

    #[test]
    fn a_later_review_is_told_what_became_of_the_findings() {
        use crate::pipeline::findings::{Report, Stand};
        let place = |repo: &str| Place {
            repo: repo.into(),
            path: format!("/w/K-1/{repo}").into(),
            start: "aaa".into(),
        };
        let mut run = crate::pipeline::commands::tests::run_at("code", Default::default(), None);
        run.places = vec![place("api"), place("web")];
        let first = review_scope(&run, &run.places[0], "aaa", "bbb");
        assert!(first.contains("`git diff aaa bbb`") && first.contains("web"));
        assert!(!first.contains("reviewed already") && !first.contains("Earlier"));

        let of = |title: &str| findings::tests::finding(Severity::Major, title);
        let report = |repo: &str, findings| Report {
            to: "bbb".into(),
            ..findings::tests::report(repo, "bbb", findings)
        };
        let mut reports = [
            report("web", vec![of("Elsewhere")]),
            report("api", vec![of("Mended"), of("Meant"), of("Settled")]),
        ];
        run.book.take(&mut reports);
        run.book.findings[1].stand = Stand::Fixed;
        run.book.findings[2].stand = Stand::Disputed {
            why: "It is\n```\nmeant so".into(),
            insists: false,
        };
        run.book.findings[3].stand = Stand::Agreed {
            why: "Not here".into(),
        };
        let scope = review_scope(&run, &run.places[0], "bbb", "ccc");
        for part in [
            "`git diff bbb ccc`",
            "`git diff aaa ccc`",
            "reviewed already",
            "R2 ·",
            "`R2: the title`",
            "says that it is fixed",
            "> ```\n> meant so",
            "settled it, for this reason:\n> Not here",
        ] {
            assert!(scope.contains(part), "{part}: {scope}");
        }
        assert!(!scope.contains("Elsewhere"));
    }
}
