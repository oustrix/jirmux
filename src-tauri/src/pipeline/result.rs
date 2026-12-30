//! The `jirmux-result` block: how an agent's answer says what it has done.

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::command_step::CommandRun;
use super::findings::{FindingAnswer, Report};
use super::prompts;
use super::scheme::ResultKind;
use super::stand::{StandCheck, StandPlan};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct WantedRepo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub why: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Solution {
    /// Markdown.
    pub text: String,
    pub repos: Vec<WantedRepo>,
    /// What has to be answered before the solution is approved.
    pub questions: Vec<String>,
    /// `None`: it was made before a solution listed them.
    #[serde(default)]
    pub decisions: Option<Vec<Decision>>,
    /// Those a large task is written in, each by an agent of its own; empty when one
    /// does it all.
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// The work in one repository.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Part {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub does: String,
    /// The repositories whose parts have to be done before it.
    #[serde(default)]
    pub after: Vec<String>,
}

/// A choice the solution makes, or leaves to the user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Decision {
    /// Given by jirmux: its place in the list, from 1.
    #[serde(default)]
    pub id: u32,
    pub question: String,
    /// At least two.
    pub options: Vec<String>,
    /// The number of one of them, from 1.
    #[serde(default)]
    pub recommended: Option<u32>,
    /// It can be undone later without loss.
    #[serde(default)]
    pub reversible: bool,
    /// It keeps to what the task asks.
    #[serde(default)]
    pub in_scope: bool,
    #[serde(default)]
    pub why: String,
}

impl Decision {
    /// It need not be the user's.
    pub fn is_clear(&self) -> bool {
        self.recommended.is_some() && self.reversible && self.in_scope
    }

    /// By its number, from 1.
    pub fn option(&self, number: u32) -> Option<&str> {
        let index = (number as usize).checked_sub(1)?;
        self.options.get(index).map(String::as_str)
    }
}

impl Solution {
    /// How many of its decisions are the user's.
    pub fn yours(&self) -> usize {
        let decisions = self.decisions.iter().flatten();
        decisions.filter(|d| !d.is_clear()).count()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct RepoDone {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub done: String,
    #[serde(default)]
    pub deviations: Vec<String>,
}

/// What an analytics task brings: no code, but a text for its issue.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Research {
    /// How it works today and what is connected with it, in Markdown.
    pub text: String,
    /// Those that are settled stay among them.
    pub points: Vec<ResearchPoint>,
    /// What the user puts into the issue, in Markdown.
    pub summary: String,
}

/// Something to talk about with the user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ResearchPoint {
    /// Given by the agent, and the same in every later result.
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub question: String,
    /// What the sources say about it.
    #[serde(default)]
    pub known: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub recommended: String,
    /// What was settled; empty while it is open.
    #[serde(default)]
    pub agreed: String,
}

impl Research {
    /// The numbers of the points of `old` that are not here any more.
    pub fn lost(&self, old: &Research) -> Vec<u32> {
        let here = |id| self.points.iter().any(|p| p.id == id);
        let old = old.points.iter().map(|p| p.id);
        old.filter(|id| !here(*id)).collect()
    }
}

/// What the unit tests must check.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct TestPlan {
    pub points: Vec<TestPoint>,
    /// What unit tests cannot check.
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct TestPoint {
    /// Given by jirmux: its place in the plan, from 1.
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub why: String,
}

/// Whether they do.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct TestCheck {
    pub points: Vec<PointCheck>,
    /// What fails and is not of the plan.
    pub failures: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PointCheck {
    /// Of the `TestPoint`.
    pub id: u32,
    pub verdict: Verdict,
    /// The name of the test.
    #[serde(default)]
    pub test: String,
    #[serde(default)]
    pub note: String,
    /// What the point says, set by jirmux: the plan may be made anew.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub check: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Verdict {
    Passed,
    Failed,
    /// No test checks it.
    Missing,
}

impl TestCheck {
    pub fn name_points(&mut self, plan: &TestPlan) {
        for found in &mut self.points {
            if let Some(point) = plan.points.iter().find(|p| p.id == found.id) {
                (found.repo, found.check) = (point.repo.clone(), point.check.clone());
            }
        }
    }

    /// Nothing is left for the user to decide.
    pub fn is_good(&self) -> bool {
        self.failures.is_empty() && self.points.iter().all(|p| p.verdict == Verdict::Passed)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum StepResult {
    Solution(Solution),
    Code {
        repos: Vec<RepoDone>,
        /// To the findings of the review it was sent.
        #[serde(default)]
        answers: Vec<FindingAnswer>,
    },
    Research(Research),
    TestPlan(TestPlan),
    TestCheck(TestCheck),
    StandPlan(StandPlan),
    StandCheck(StandCheck),
    Text {
        text: String,
    },
    /// jirmux writes it, no agent. The findings are in `Run::book`.
    Review {
        reports: Vec<Report>,
    },
    /// The same of a step that runs a command.
    Command {
        runs: Vec<CommandRun>,
    },
}

#[derive(Debug, PartialEq)]
pub enum Block {
    /// The answer has no block: a question, or the agent gave up.
    None,
    /// Why the block cannot be taken, told back to the agent.
    Bad(String),
    NeedsRepos(Vec<WantedRepo>),
    Result(StepResult),
}

/// The last block of an answer, read as the result of a step of `kind`.
pub fn read_block(answer: &str, kind: ResultKind) -> Block {
    let json = match last_block(answer) {
        None => return Block::None,
        Some(Err(e)) => return Block::Bad(e),
        Some(Ok(json)) => json,
    };
    read(&json, kind).unwrap_or_else(Block::Bad)
}

/// What the last `jirmux-result` fence holds. A fence inside another one is
/// that one's text, so the outer fences have to be followed too.
fn last_block(answer: &str) -> Option<Result<String, String>> {
    let mut last = None;
    // The open fence: its character, its length, and the lines of a result.
    let mut open: Option<(char, usize, Option<Vec<&str>>)> = None;
    for line in answer.lines() {
        let trimmed = line.trim();
        let mark = trimmed.chars().next().unwrap_or(' ');
        let len = trimmed.chars().take_while(|&c| c == mark).count();
        let fence = (mark == '`' || mark == '~') && len >= 3;
        let info = if fence { trimmed[len..].trim() } else { "" };
        match &mut open {
            Some((of, least, body)) => {
                if fence && mark == *of && len >= *least && info.is_empty() {
                    if let Some(body) = body {
                        last = Some(Ok(body.join("\n")));
                    }
                    open = None;
                } else if let Some(body) = body {
                    body.push(line);
                }
            }
            // Backticks after the fence make the line inline code.
            None if fence && !(mark == '`' && info.contains('`')) => {
                let result = mark == '`' && info.starts_with("jirmux-result");
                open = Some((mark, len, result.then(Vec::new)));
            }
            None => {}
        }
    }
    if let Some((_, _, Some(_))) = open {
        return Some(Err("the last `jirmux-result` block is not closed".into()));
    }
    last
}

/// A model writes the JSON: a `null` is taken as a field left out. And what the
/// user approves is sent on: it may hold nothing they cannot see.
pub(super) fn tidy(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(tidy);
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        Value::String(text) => *text = tidy_text(text),
        _ => {}
    }
}

pub(super) fn tidy_text(text: &str) -> String {
    // They part lines, though not every font shows it.
    let mut text = text.replace(['\u{2028}', '\u{2029}'], "\n");
    text.retain(|c| !unseen(c));
    text
}

/// Characters that draw nothing or turn the text around, some of which can
/// spell words for a model. Not the joiner and the selector of emoji.
fn unseen(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' => true,
        // Fillers and a blank that pass for letters.
        '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{2800}' => true,
        '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' => true,
        '\u{fe00}'..='\u{fe0e}' | '\u{e0000}'..='\u{e0fff}' => true,
        c => c.is_control(),
    }
}

/// One top-level field, empty when left out. Read by itself so that an error
/// names it: the agent has few tries.
fn field<T: DeserializeOwned + Default>(value: &Value, name: &str) -> Result<T, String> {
    value.get(name).map_or_else(
        || Ok(T::default()),
        |v| T::deserialize(v).map_err(|e| format!("`{name}` does not fit: {e}")),
    )
}

fn read(json: &str, kind: ResultKind) -> Result<Block, String> {
    let mut value: Value =
        serde_json::from_str(json).map_err(|e| format!("the block is not valid JSON: {e}"))?;
    if !value.is_object() {
        return Err("the block must hold a JSON object".into());
    }
    tidy(&mut value);
    let needs: Vec<WantedRepo> = field(&value, "needs_repos")?;
    if !needs.is_empty() {
        if kind != ResultKind::Code {
            return Err("`needs_repos` is only for a step that writes code".into());
        }
        return Ok(Block::NeedsRepos(wanted(needs, "needs_repos")?));
    }
    let result = match kind {
        ResultKind::Solution => {
            let solution = Solution {
                text: field(&value, "text")?,
                repos: field(&value, "repos")?,
                questions: field(&value, "questions")?,
                decisions: field(&value, "decisions")?,
                parts: field(&value, "parts")?,
            };
            filled(&solution.text, "text")?;
            if solution.repos.is_empty() {
                return Err("`repos` is empty: name each repository that has to change".into());
            }
            let repos = wanted(solution.repos, "repos")?;
            StepResult::Solution(Solution {
                parts: parted(solution.parts, &repos)?,
                repos,
                decisions: Some(decided(solution.decisions)?),
                ..solution
            })
        }
        ResultKind::Research => {
            let research = Research {
                text: field(&value, "text")?,
                points: numbered(field(&value, "points")?)?,
                summary: field(&value, "summary")?,
            };
            filled(&research.text, "text")?;
            filled(&research.summary, "summary")?;
            StepResult::Research(research)
        }
        ResultKind::Code => {
            let repos: Vec<RepoDone> = field(&value, "repos")?;
            if repos.is_empty() {
                return Err(
                    "`repos` is empty: say what was done in each repository, or ask for \
                     one with `needs_repos`"
                        .into(),
                );
            }
            StepResult::Code {
                repos: done(repos)?,
                answers: field(&value, "answers")?,
            }
        }
        ResultKind::TestPlan => {
            let mut plan = TestPlan {
                points: field(&value, "points")?,
                text: field(&value, "text")?,
            };
            if plan.points.is_empty() && plan.text.trim().is_empty() {
                return Err(
                    "`points` is empty: then say in `text` why nothing is to be checked".into(),
                );
            }
            for (point, id) in plan.points.iter_mut().zip(1..) {
                point.id = id;
                point.repo = repo_name(&point.repo, "repo")?;
                if point.check.trim().is_empty() {
                    return Err(format!("the point {id} does not say what to `check`"));
                }
            }
            StepResult::TestPlan(plan)
        }
        ResultKind::TestCheck => StepResult::TestCheck(TestCheck {
            points: field(&value, "points")?,
            failures: field(&value, "failures")?,
        }),
        ResultKind::StandPlan => {
            let plan = StandPlan {
                points: field(&value, "points")?,
                prepare: field(&value, "prepare")?,
                unknown: field(&value, "unknown")?,
                text: field(&value, "text")?,
            };
            StepResult::StandPlan(plan.read()?)
        }
        ResultKind::StandCheck => {
            let check = StandCheck {
                points: field(&value, "points")?,
                prepare: field(&value, "prepare")?,
                unknown: field(&value, "unknown")?,
            };
            StepResult::StandCheck(check.read()?)
        }
        ResultKind::Text => {
            let text: String = field(&value, "text")?;
            filled(&text, "text")?;
            StepResult::Text { text }
        }
    };
    Ok(Block::Result(result))
}

/// The number an agent has given to a point: from 1, and no other has it.
pub(super) fn own_id(seen: &mut HashSet<u32>, id: u32) -> Result<(), String> {
    if id == 0 {
        return Err("`points`: each one needs an `id`, a number from 1".into());
    }
    if !seen.insert(id) {
        return Err(format!("`points`: the id {id} is used twice"));
    }
    Ok(())
}

fn numbered(mut points: Vec<ResearchPoint>) -> Result<Vec<ResearchPoint>, String> {
    let mut seen = HashSet::new();
    for point in &mut points {
        let id = point.id;
        own_id(&mut seen, id)?;
        for text in [
            &mut point.question,
            &mut point.known,
            &mut point.recommended,
            &mut point.agreed,
        ] {
            *text = text.trim().into();
        }
        if point.question.is_empty() {
            return Err(format!("`points`: the point {id} has no `question`"));
        }
        point.options.retain(|o| !o.trim().is_empty());
    }
    Ok(points)
}

fn decided(decisions: Option<Vec<Decision>>) -> Result<Vec<Decision>, String> {
    let mut decisions =
        decisions.ok_or_else(|| format!("`decisions` is missing. {}", prompts::DECISIONS))?;
    for (decision, id) in decisions.iter_mut().zip(1..) {
        let bad = |e: &str| Err(format!("`decisions`: the decision {id} {e}"));
        decision.id = id;
        decision.question = decision.question.trim().into();
        for option in &mut decision.options {
            *option = option.trim().into();
        }
        if decision.question.is_empty() {
            return bad("has no question");
        }
        if decision.options.len() < 2 {
            return bad("has fewer than two options");
        }
        if decision.options.iter().any(String::is_empty) {
            return bad("has an empty option");
        }
        if let Some(number) = decision.recommended
            && decision.option(number).is_none()
        {
            return bad("has a `recommended` that is not the number of one of its options, from 1");
        }
    }
    Ok(decisions)
}

/// One for each of `repos`, in an order that can be kept. A single one is none.
fn parted(mut parts: Vec<Part>, repos: &[WantedRepo]) -> Result<Vec<Part>, String> {
    if parts.len() < 2 {
        return Ok(Vec::new());
    }
    let mut names = HashSet::new();
    for part in &mut parts {
        part.repo = repo_name(&part.repo, "parts")?;
        let repo = &part.repo;
        if !repos.iter().any(|r| r.name == *repo) {
            return Err(format!("`parts`: `{repo}` is not among `repos`"));
        }
        if !names.insert(repo.clone()) {
            return Err(format!("`parts`: `{repo}` has two parts"));
        }
        part.does = part.does.trim().into();
        if part.does.is_empty() {
            return Err(format!("`parts`: the part `{repo}` has no `does`"));
        }
        for before in &mut part.after {
            *before = repo_name(before, "after")?;
        }
        part.after.sort();
        part.after.dedup();
    }
    if let Some(left) = repos.iter().find(|r| !names.contains(&r.name)) {
        return Err(format!("`parts`: `{}` has no part", left.name));
    }
    for Part { repo, after, .. } in &parts {
        if let Some(stray) = after.iter().find(|name| !names.contains(*name)) {
            return Err(format!(
                "`parts`: `{repo}` comes after `{stray}`, which is no part"
            ));
        }
    }
    match circle(&parts) {
        names if names.is_empty() => Ok(parts),
        names => Err(format!(
            "`parts` wait for each other in a circle: {}",
            names.join(", ")
        )),
    }
}

/// The parts that can never begin, as they wait for each other.
pub fn circle(parts: &[Part]) -> Vec<&str> {
    // Takes away what can be done, until nothing is left or nothing can be.
    let mut left: Vec<&Part> = parts.iter().collect();
    loop {
        let waits = |p: &Part| left.iter().any(|other| p.after.contains(&other.repo));
        let next: Vec<&Part> = left.iter().copied().filter(|p| waits(p)).collect();
        if next.len() == left.len() {
            return next.iter().map(|p| p.repo.as_str()).collect();
        }
        left = next;
    }
}

fn filled(text: &str, field: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("`{field}` is empty"));
    }
    Ok(())
}

fn repo_name(name: &str, field: &str) -> Result<String, String> {
    match name.trim() {
        "" => Err(format!("`{field}` has an empty repository name")),
        name => Ok(name.to_string()),
    }
}

/// Appends `more` to `all`, both of which may be empty.
fn join(all: &mut String, more: &str) {
    if !all.is_empty() && !more.is_empty() {
        all.push_str("; ");
    }
    all.push_str(more);
}

/// Each repository once, with every reason it was named for.
fn wanted(repos: Vec<WantedRepo>, field: &str) -> Result<Vec<WantedRepo>, String> {
    let mut out: Vec<WantedRepo> = Vec::new();
    for repo in repos {
        let name = repo_name(&repo.name, field)?;
        match out.iter_mut().find(|r| r.name == name) {
            Some(seen) => join(&mut seen.why, &repo.why),
            None => out.push(WantedRepo { name, ..repo }),
        }
    }
    Ok(out)
}

fn done(repos: Vec<RepoDone>) -> Result<Vec<RepoDone>, String> {
    let mut out: Vec<RepoDone> = Vec::new();
    for mut repo in repos {
        repo.repo = repo_name(&repo.repo, "repo")?;
        match out.iter_mut().find(|r| r.repo == repo.repo) {
            Some(seen) => {
                join(&mut seen.done, &repo.done);
                seen.deviations.append(&mut repo.deviations);
            }
            None => out.push(repo),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::findings::Answered;

    fn block(json: &str) -> String {
        format!("```jirmux-result\n{json}\n```")
    }

    fn wanted(name: &str, why: &str) -> WantedRepo {
        WantedRepo {
            name: name.into(),
            why: why.into(),
        }
    }

    fn text(of: &str) -> Block {
        Block::Result(StepResult::Text { text: of.into() })
    }

    #[test]
    fn the_parts_fit_the_repositories_and_can_be_done_in_some_order() {
        let read = |parts: &str| {
            let text = format!(
                r#"{{"text": "x", "repos": [{{"name": "a"}}, {{"name": "b"}}], "decisions": [], "parts": {parts}}}"#
            );
            read_block(&block(&text), ResultKind::Solution)
        };
        let Block::Result(StepResult::Solution(solution)) = read(
            r#"[{"repo": "a", "does": "A"}, {"repo": "b", "does": "B", "after": ["a", "a"]}]"#,
        ) else {
            panic!("not taken")
        };
        assert_eq!(solution.parts[1].after, ["a"]);
        // One is none.
        for none in [r#"[{"repo": "a", "does": "A"}]"#, "[]", "null"] {
            assert!(
                matches!(read(none), Block::Result(StepResult::Solution(s)) if s.parts.is_empty())
            );
        }
        for (bad, why) in [
            (
                r#"[{"repo": "a", "does": "A"}, {"repo": "c", "does": "C"}]"#,
                "`c` is not among",
            ),
            (
                r#"[{"repo": "a", "does": "A"}, {"repo": "a", "does": "C"}]"#,
                "two parts",
            ),
            (
                r#"[{"repo": "a", "does": "A"}, {"repo": "b"}]"#,
                "no `does`",
            ),
            (
                r#"[{"repo": "a", "does": "A", "after": ["x"]}, {"repo": "b", "does": "B"}]"#,
                "is no part",
            ),
            (
                r#"[{"repo": "a", "does": "A", "after": ["b"]}, {"repo": "b", "does": "B", "after": ["a"]}]"#,
                "in a circle: a, b",
            ),
        ] {
            let Block::Bad(e) = read(bad) else {
                panic!("{bad}")
            };
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn a_research_is_read() {
        let read = |json: &str| read_block(&block(json), ResultKind::Research);
        let full = r#"{"text": "Now", "summary": "For Jira", "points": [
            {"id": 2, "question": " Which? ", "known": "Two", "options": ["a", " "],
             "recommended": "a"},
            {"id": 1, "question": "New API?", "agreed": "No"}]}"#;
        let Block::Result(StepResult::Research(research)) = read(full) else {
            panic!("{:?}", read(full));
        };
        assert_eq!((&*research.text, &*research.summary), ("Now", "For Jira"));
        let [open, settled] = &research.points[..] else {
            panic!("{research:?}");
        };
        assert_eq!((open.id, &*open.question, &*open.agreed), (2, "Which?", ""));
        assert_eq!(open.options, ["a"]);
        assert_eq!((settled.id, &*settled.agreed), (1, "No"));
        // Nothing may be left to talk about.
        let bare = r#"{"text": "Now", "summary": "For Jira"}"#;
        assert!(matches!(read(bare), Block::Result(_)));
        for (json, fault) in [
            (r#"{"summary": "S"}"#, "`text`"),
            (r#"{"text": "T", "summary": " "}"#, "`summary`"),
            (
                r#"{"text": "T", "summary": "S", "points": [{"question": "Q"}]}"#,
                "`id`",
            ),
            (
                r#"{"text": "T", "summary": "S", "points": [{"id": 1}]}"#,
                "`question`",
            ),
            (
                r#"{"text": "T", "summary": "S", "points": [{"id": 1, "question": "Q"}, {"id": 1, "question": "R"}]}"#,
                "twice",
            ),
        ] {
            match read(json) {
                Block::Bad(e) => assert!(e.contains(fault), "{e}"),
                other => panic!("{json}: {other:?}"),
            }
        }
    }

    #[test]
    fn reads_the_last_block() {
        let two = format!(
            "First:\n{}\nBetter:\n{}\nDone.",
            block(r#"{"text": "one"}"#),
            block(r#"{"text": "two"}"#)
        );
        assert_eq!(read_block(&two, ResultKind::Text), text("two"));

        // A block quoted in a longer fence is prose.
        let quoted = format!(
            "{}\nAn example:\n````markdown\n{}\n````\n",
            block(r#"{"text": "real"}"#),
            block(r#"{"text": "quoted"}"#)
        );
        assert_eq!(read_block(&quoted, ResultKind::Text), text("real"));

        // Longer fences and a closing line longer than the opening one.
        let long = "````jirmux-result\n{\"text\": \"long\"}\n`````";
        assert_eq!(read_block(long, ResultKind::Text), text("long"));
    }

    #[test]
    fn reads_a_block_however_it_is_laid_out() {
        for answer in [
            "```jirmux-result\r\n{\"text\": \"x\"}\r\n```\r\n",
            "1. Done:\n\n      ```jirmux-result\n      {\"text\": \"x\"}\n      ```",
            "```jirmux-result   \n{\"text\": \"x\"}\n```  ",
            "```jirmux-result json\n{\"text\": \"x\"}\n```",
            "```jirmux-result\n{\"text\": \"x\"}\n```\n\nTell me if anything is off.",
        ] {
            assert_eq!(
                read_block(answer, ResultKind::Text),
                text("x"),
                "{answer:?}"
            );
        }
    }

    #[test]
    fn keeps_fences_inside_the_text() {
        let answer = block(r#"{"text": "Do:\n```rust\nfn a() {}\n```"}"#);
        assert_eq!(
            read_block(&answer, ResultKind::Text),
            text("Do:\n```rust\nfn a() {}\n```")
        );
    }

    #[test]
    fn prose_only_is_no_block() {
        for answer in [
            "Which database do you mean?",
            "```json\n{\"text\": \"x\"}\n```",
            "Use the ```jirmux-result``` block.",
            "````\n```jirmux-result\n{}\n```\n````",
        ] {
            assert_eq!(
                read_block(answer, ResultKind::Text),
                Block::None,
                "{answer}"
            );
        }
    }

    #[test]
    fn names_what_is_wrong() {
        use ResultKind::{Code, Solution, Text};
        let repos = r#""repos": [{"name": "api"}]"#;
        let cases = [
            (Text, "{".into(), "not valid JSON"),
            (Text, r#"["x"]"#.into(), "JSON object"),
            (Text, r#"{"text": ""}"#.into(), "`text`"),
            (Text, "{}".into(), "`text`"),
            (Solution, format!(r#"{{"text": null, {repos}}}"#), "`text`"),
            (Solution, r#"{"text": "x", "repos": []}"#.into(), "`repos`"),
            (Solution, r#"{"text": "x"}"#.into(), "`repos`"),
            (
                Solution,
                r#"{"text": "x", "repos": [{"name": " "}]}"#.into(),
                "`repos` has an empty repository name",
            ),
            (
                Solution,
                r#"{"text": "x", "repos": "api"}"#.into(),
                "`repos`",
            ),
            (Code, r#"{"repos": [{"done": "x"}]}"#.into(), "`repo`"),
            (Code, r#"{"needs_repos": [{}]}"#.into(), "`needs_repos`"),
            (Code, "{}".into(), "`repos`"),
            (Code, r#"{"needs_repos": []}"#.into(), "`repos`"),
            (
                Code,
                r#"{"repositories": [{"repo": "api"}]}"#.into(),
                "`repos`",
            ),
            // A wrong type is told with its field: the agent has two tries.
            (
                Solution,
                format!(r#"{{"text": "x", {repos}, "questions": "none"}}"#),
                "`questions`",
            ),
            (
                Solution,
                r#"{"text": "x", "repos": ["api"]}"#.into(),
                "`repos`",
            ),
            (
                Solution,
                format!(r#"{{"text": "x", {repos}}}"#),
                "`decisions`",
            ),
            (Solution, format!(r#"{{"text": 1, {repos}}}"#), "`text`"),
            (Code, r#"{"needs_repos": "web"}"#.into(), "`needs_repos`"),
        ];
        for (kind, json, part) in cases {
            match read_block(&block(&json), kind) {
                Block::Bad(e) => assert!(e.contains(part), "{json}: {e}"),
                other => panic!("{json}: {other:?}"),
            }
        }

        // A block that was never closed is not taken for a question.
        let open = format!(
            "{}\n```jirmux-result\n{{\"text\": \"x\"}}",
            block(r#"{"text": "old"}"#)
        );
        match read_block(&open, Text) {
            Block::Bad(e) => assert!(e.contains("not closed"), "{e}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn missing_and_null_fields_are_empty() {
        let answer = block(
            r#"{"text": "x", "repos": [{"name": "api", "why": null}], "questions": null, "decisions": [], "extra": 1}"#,
        );
        assert_eq!(
            read_block(&answer, ResultKind::Solution),
            Block::Result(StepResult::Solution(Solution {
                text: "x".into(),
                repos: vec![wanted("api", "")],
                questions: Vec::new(),
                decisions: Some(Vec::new()),
                parts: Vec::new(),
            }))
        );
        let answer = block(r#"{"repos": [{"repo": "api"}], "needs_repos": null}"#);
        assert_eq!(
            read_block(&answer, ResultKind::Code),
            Block::Result(StepResult::Code {
                repos: vec![RepoDone {
                    repo: "api".into(),
                    done: String::new(),
                    deviations: Vec::new(),
                }],
                answers: Vec::new(),
            })
        );
    }

    #[test]
    fn merges_the_same_repository() {
        let answer = block(
            r#"{"text": "x", "repos": [{"name": "api", "why": "a"}, {"name": "web"},
                {"name": " api ", "why": "b"}], "decisions": []}"#,
        );
        match read_block(&answer, ResultKind::Solution) {
            Block::Result(StepResult::Solution(s)) => {
                assert_eq!(s.repos, [wanted("api", "a; b"), wanted("web", "")]);
            }
            other => panic!("{other:?}"),
        }
        let answer = block(
            r#"{"repos": [{"repo": "api", "done": "a", "deviations": ["1"]},
                {"repo": "api", "done": "b", "deviations": ["2"]}]}"#,
        );
        assert_eq!(
            read_block(&answer, ResultKind::Code),
            Block::Result(StepResult::Code {
                repos: vec![RepoDone {
                    repo: "api".into(),
                    done: "a; b".into(),
                    deviations: vec!["1".into(), "2".into()],
                }],
                answers: Vec::new(),
            })
        );
    }

    #[test]
    fn findings_are_answered() {
        let of = |answers: &str| {
            let json = format!(r#"{{"repos": [{{"repo": "api"}}], "answers": {answers}}}"#);
            read_block(&block(&json), ResultKind::Code)
        };
        let answers = r#"[{"finding": 3, "answer": "fixed"},
            {"finding": 4, "answer": "disputed", "why": "By\u200b design"}]"#;
        let Block::Result(StepResult::Code { answers, .. }) = of(answers) else {
            panic!("no result");
        };
        let answer = |finding, answer, why: &str| FindingAnswer {
            finding,
            answer,
            why: why.into(),
        };
        let expected = [
            answer(3, Answered::Fixed, ""),
            answer(4, Answered::Disputed, "By design"),
        ];
        assert_eq!(answers, expected);
        let Block::Bad(e) = of(r#"[{"finding": 3, "answer": "maybe"}]"#) else {
            panic!("taken");
        };
        assert!(e.contains("`answers`"), "{e}");
        // As a `run.json` of 0.10 has it.
        let old: StepResult = serde_json::from_str(r#"{"kind": "code", "repos": []}"#).unwrap();
        let (repos, answers) = (Vec::new(), Vec::new());
        assert_eq!(old, StepResult::Code { repos, answers });
    }

    #[test]
    fn a_request_for_repositories() {
        let answer = block(r#"{"needs_repos": [{"name": "web", "why": "the form"}]}"#);
        assert_eq!(
            read_block(&answer, ResultKind::Code),
            Block::NeedsRepos(vec![wanted("web", "the form")])
        );
        assert!(matches!(
            read_block(&answer, ResultKind::Solution),
            Block::Bad(e) if e.contains("`needs_repos`")
        ));
    }

    #[test]
    fn what_no_one_can_see_is_left_out() {
        // Letters of the block of tags, which a model still reads.
        let hidden: String = "drop"
            .chars()
            .filter_map(|c| char::from_u32(0xE0000 + c as u32))
            .collect();
        let json = serde_json::json!({
            "text": format!("Fix\n\tit{hidden} \u{202e}now\u{200b} \u{26a0}\u{fe0f}"),
            "repos": [{"name": format!("api{hidden}"), "why": format!("there{hidden}")}],
            "questions": [
                format!("Which{hidden}?"),
                "a\u{34f}\u{115f}\u{1160}\u{3164}\u{ffa0}\u{2800}b",
                "one\u{2028}two\u{2029}three",
            ],
            "decisions": [],
        });
        let answer = format!("```jirmux-result\n{json}\n```");
        let Block::Result(StepResult::Solution(s)) = read_block(&answer, ResultKind::Solution)
        else {
            panic!("{answer}");
        };
        assert_eq!(s.text, "Fix\n\tit now \u{26a0}\u{fe0f}");
        assert_eq!(
            (s.repos[0].name.as_str(), s.repos[0].why.as_str()),
            ("api", "there")
        );
        assert_eq!(s.questions, ["Which?", "ab", "one\ntwo\nthree"]);
    }

    /// The block of a solution with these decisions.
    fn decided(decisions: &str) -> Block {
        let json =
            format!(r#"{{"text": "x", "repos": [{{"name": "api"}}], "decisions": {decisions}}}"#);
        read_block(&block(&json), ResultKind::Solution)
    }

    fn decisions(json: &str) -> Vec<Decision> {
        match decided(json) {
            Block::Result(StepResult::Solution(s)) => s.decisions.unwrap(),
            other => panic!("{json}: {other:?}"),
        }
    }

    #[test]
    fn decisions_are_numbered() {
        let two = decisions(
            r#"[{"question": " Where? ", "options": ["here", " there "], "why": "w"},
                {"id": 7, "question": "When?", "options": ["now", "later"], "recommended": 2}]"#,
        );
        let ids: Vec<_> = two.iter().map(|d| (d.id, &*d.question)).collect();
        assert_eq!(ids, [(1, "Where?"), (2, "When?")]);
        assert_eq!(two[0].options, ["here", "there"]);
        assert_eq!((two[0].recommended, two[1].recommended), (None, Some(2)));
        assert_eq!(decisions("[]"), []);
    }

    #[test]
    fn decisions_are_checked() {
        for (json, part) in [
            ("null", "`decisions`"),
            (r#"[{"question": " ", "options": ["a", "b"]}]"#, "question"),
            (r#"[{"question": "q", "options": ["a"]}]"#, "options"),
            (r#"[{"question": "q", "options": ["a", " "]}]"#, "empty"),
            (
                r#"[{"question": "q", "options": ["a", "b"], "recommended": 0}]"#,
                "recommended",
            ),
            (
                r#"[{"question": "q", "options": ["a", "b"], "recommended": 3}]"#,
                "recommended",
            ),
        ] {
            match decided(json) {
                Block::Bad(e) => assert!(e.contains(part), "{json}: {e}"),
                other => panic!("{json}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_flag_left_out_is_no() {
        let clear = |more: &str| {
            let json = format!(r#"[{{"question": "q", "options": ["a", "b"]{more}}}]"#);
            decisions(&json)[0].is_clear()
        };
        assert!(!clear(r#", "recommended": 1, "in_scope": true"#));
        assert!(!clear(r#", "recommended": 1, "reversible": true"#));
        assert!(!clear(r#", "reversible": true, "in_scope": true"#));
        assert!(clear(
            r#", "recommended": 1, "reversible": true, "in_scope": true"#
        ));
    }

    #[test]
    fn an_older_solution_loads() {
        let json = r#"{"text": "a", "repos": [], "questions": []}"#;
        let solution: Solution = serde_json::from_str(json).unwrap();
        assert_eq!(solution.decisions, None);
    }

    #[test]
    fn reads_a_test_plan() {
        let read = |json: &str| read_block(&block(json), ResultKind::TestPlan);
        let json = r#"{"points": [{"id": 7, "repo": " api ", "check": "An empty name is refused", "why": "It is a key"}, {"repo": "web", "check": "b"}]}"#;
        let Block::Result(StepResult::TestPlan(plan)) = read(json) else {
            panic!("no plan");
        };
        // The numbers are jirmux's.
        let ids: Vec<_> = plan.points.iter().map(|p| (p.id, &*p.repo)).collect();
        assert_eq!(ids, [(1, "api"), (2, "web")]);
        assert!(matches!(
            read(r#"{"points": [], "text": "Only configs"}"#),
            Block::Result(_)
        ));
        for (json, why) in [
            ("{}", "`points` is empty"),
            (r#"{"points": [{"repo": "api"}]}"#, "point 1"),
            (r#"{"points": [{"check": "a"}]}"#, "repository name"),
        ] {
            let Block::Bad(error) = read(json) else {
                panic!("{json}");
            };
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn reads_a_test_check() {
        let read = |json: &str| read_block(&block(json), ResultKind::TestCheck);
        let json = r#"{"points": [{"id": 1, "verdict": "passed", "test": "TestA"}, {"id": 2, "verdict": "missing", "note": "n"}]}"#;
        let Block::Result(StepResult::TestCheck(check)) = read(json) else {
            panic!("no check");
        };
        assert_eq!(check.points[1].verdict, Verdict::Missing);
        assert!(!check.is_good());
        let good = TestCheck {
            points: check.points[..1].to_vec(),
            failures: Vec::new(),
        };
        assert!(good.is_good());
        let failures = vec!["TestOld".to_string()];
        assert!(!TestCheck { failures, ..good }.is_good());
        for json in [
            r#"{"points": [{"id": 1, "verdict": "fine"}]}"#,
            r#"{"points": [{"verdict": "passed"}]}"#,
        ] {
            assert!(matches!(read(json), Block::Bad(_)), "{json}");
        }
    }
}
