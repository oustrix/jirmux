//! Every text sent to an agent.

use std::path::Path;

use super::agents::{Access, Agent, Skill};
use super::engine::{Owed, Place, Run};
use super::result::{Solution, StepResult, WantedRepo};
use super::scheme::{PipeKind, PipeStep, ResultKind};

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
    parts.push(fixed_text(agent.access, kind));
    parts.join("\n\n")
}

/// The part of the note jirmux adds to any prompt; `kind` is unknown where the
/// agent is shown outside a step.
pub fn fixed_text(access: Access, kind: Option<ResultKind>) -> String {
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
    if kind == Some(ResultKind::Code) {
        text.push_str(
            "- Commit all your changes before you end with the block.\n\
             - If you cannot go on without a repository that is not there, end with a block \
             holding only `{\"needs_repos\": [{\"name\": \"…\", \"why\": \"…\"}]}`.\n",
        );
    }
    let (about, example) = match kind {
        None => return text,
        Some(ResultKind::Solution) => (
            "`text` is the solution in markdown, `repos` each repository that has to change, \
             `questions` what must be answered before it can be approved (empty if nothing).",
            r#"{"text": "What changes and why", "repos": [{"name": "api", "why": "the endpoint is there"}], "questions": []}"#,
        ),
        Some(ResultKind::Code) => (
            "For each repository: what was done and where you left the solution (empty if \
             nowhere).",
            r#"{"repos": [{"repo": "api", "done": "Added the endpoint", "deviations": []}]}"#,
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
            "The solution the user approved:\n\n{}",
            solution_text(approved)
        ));
    }
    let before = run.scheme.ancestors(&step.id);
    let edits = run.scheme.access_of(&step.id, &run.agents) == Some(Access::Edit);
    for done in run.scheme.steps.iter().filter(|s| before.contains(&s.id)) {
        let text = match run.steps.get(&done.id).and_then(|s| s.result.as_ref()) {
            // The last one proposed may not be the one approved.
            Some(StepResult::Solution(_)) if run.approved.is_some() => continue,
            // The approval's card does not show it, and it may have changed since:
            // an agent that writes is told only what the user has approved. The
            // Architect has read it.
            Some(StepResult::Text { .. }) if edits && !run.scheme.past_approval(&done.id) => {
                continue;
            }
            Some(result) => result_text(result),
            None => continue,
        };
        parts.push(format!(
            "The result of the step \"{}\":\n\n{text}",
            done.name
        ));
    }
    if edits {
        parts.push(format!("Work in:\n{}", places_list(&run.places)));
    }
    if let Some(s) = run.steps.get(&step.id) {
        // What was sent back is known only to the chat that proposed it.
        if let Some(result) = &s.result
            && s.owed.iter().any(|o| matches!(o, Owed::SentBack(_)))
        {
            parts.push(format!("You proposed before:\n\n{}", result_text(result)));
        }
        // The solution is above.
        let rest = s.owed.iter().filter(|&o| *o != Owed::Solution).cloned();
        parts.push(owed(run, &rest.collect::<Vec<_>>()));
    }
    parts.push(END.to_string());
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

/// One message with all a step's chat is owed, but for its task.
pub fn owed(run: &Run, owed: &[Owed]) -> String {
    let mut parts: Vec<String> = owed
        .iter()
        .filter_map(|o| match o {
            Owed::Task | Owed::GoOn => None,
            Owed::Analysis => Some(analysis_redone()),
            Owed::Solution => {
                let solution = run.approved.as_ref()?;
                Some(new_solution(solution, &run.places))
            }
            Owed::SentBack(comment) => Some(sent_back(comment)),
            Owed::ReposAdded(repos) => {
                let mut places = run.places.clone();
                places.retain(|p| repos.contains(&p.repo));
                Some(repos_added(&places))
            }
            Owed::ReposRefused(comment) => Some(repos_refused(comment)),
            Owed::BadBlock(error) => Some(bad_block(error)),
            Owed::Uncommitted(repos) => Some(uncommitted(repos)),
        })
        .collect();
    if owed.contains(&Owed::GoOn) {
        parts.push(match parts.is_empty() && !owed.contains(&Owed::Task) {
            true => go_on(),
            false => {
                "You may have been told this before: then go on from where you stopped.".into()
            }
        });
    }
    parts.join("\n\n")
}

fn result_text(result: &StepResult) -> String {
    match result {
        StepResult::Solution(s) => solution_text(s),
        StepResult::Text { text } => text.clone(),
        StepResult::Code { repos } => repos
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

pub fn sent_back(comment: &str) -> String {
    format!(
        "The user did not approve the solution and says:\n{}\n\nPropose it anew, ending your \
         answer with the whole `jirmux-result` block.",
        comment.trim()
    )
}

pub fn analysis_redone() -> String {
    "The task has changed and was analysed again: read the new analysis. Then propose the \
     solution anew, ending your answer with the whole `jirmux-result` block."
        .to_string()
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

fn places_list(places: &[Place]) -> String {
    places
        .iter()
        .map(|p| format!("- {}: {}", p.repo, p.path.display()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn repos_added(places: &[Place]) -> String {
    format!(
        "The repositories you asked for were added:\n{}\n\nGo on with your work. {END}",
        places_list(places)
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

/// The user has seen all of it on the card, see `to_full_html`.
fn solution_text(s: &Solution) -> String {
    let repos: Vec<_> = s.repos.iter().map(repo_reason).collect();
    let mut text = format!(
        "{}\n\nRepositories to change:\n{}",
        s.text,
        repos.join("\n")
    );
    if !s.questions.is_empty() {
        let questions = s.questions.join("\n- ");
        text.push_str(&format!("\n\nQuestions still open:\n- {questions}"));
    }
    text
}

pub fn new_solution(s: &Solution, places: &[Place]) -> String {
    format!(
        "The user approved a new solution. It replaces the one you worked from.\n\n{}\n\n\
         Work in:\n{}\n\n{END}",
        solution_text(s),
        places_list(places)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::model::ModelChoice;
    use crate::pipeline::result::{Block, read_block};

    fn agent(access: Access, skills: &[&str]) -> Agent {
        Agent {
            id: "a".into(),
            name: "A".into(),
            prompt: "You are A.".into(),
            model: ModelChoice::default(),
            access,
            skills: skills.iter().map(|s| s.to_string()).collect(),
            mcp: Vec::new(),
        }
    }

    #[test]
    fn the_example_in_the_note_is_valid() {
        for access in [Access::Read, Access::Edit] {
            for kind in [ResultKind::Solution, ResultKind::Code, ResultKind::Text] {
                let text = fixed_text(access, Some(kind));
                assert!(
                    matches!(read_block(&text, kind), Block::Result(_)),
                    "{text}"
                );
            }
            // Without a step there is no form to show.
            assert_eq!(
                read_block(&fixed_text(access, None), ResultKind::Text),
                Block::None
            );
        }
    }

    #[test]
    fn rules_follow_the_access_and_the_result() {
        let read = fixed_text(Access::Read, Some(ResultKind::Solution));
        assert!(!read.contains("git -C") && !read.contains("needs_repos"));
        let code = fixed_text(Access::Edit, Some(ResultKind::Code));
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
            fixed_text(Access::Read, Some(ResultKind::Text))
        );
        assert_eq!(note, expected);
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
        };
        assert!(!new_solution(&solution, &places).contains("open"));
        let solution = Solution {
            questions: vec!["Which limit?".into(), "Since when?".into()],
            ..solution
        };
        let told = new_solution(&solution, &places);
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
}
