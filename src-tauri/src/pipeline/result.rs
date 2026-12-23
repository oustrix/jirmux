//! The `jirmux-result` block: how an agent's answer says what it has done.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::scheme::ResultKind;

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
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub repos: Vec<WantedRepo>,
    /// What has to be answered before the solution is approved.
    #[serde(default)]
    pub questions: Vec<String>,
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum StepResult {
    Solution(Solution),
    Code { repos: Vec<RepoDone> },
    Text { text: String },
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
                let result = mark == '`' && info == "jirmux-result";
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

#[derive(Deserialize)]
struct Needs {
    #[serde(default)]
    needs_repos: Vec<WantedRepo>,
}

#[derive(Deserialize)]
struct Code {
    #[serde(default)]
    repos: Vec<RepoDone>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(default)]
    text: String,
}

// A model writes the JSON: a `null` is taken as a field left out.
fn drop_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(drop_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

fn fields<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    T::deserialize(value).map_err(|e| format!("the block does not fit: {e}"))
}

fn read(json: &str, kind: ResultKind) -> Result<Block, String> {
    let mut value: Value =
        serde_json::from_str(json).map_err(|e| format!("the block is not valid JSON: {e}"))?;
    if !value.is_object() {
        return Err("the block must hold a JSON object".into());
    }
    drop_nulls(&mut value);
    let needs = fields::<Needs>(&value)?.needs_repos;
    if !needs.is_empty() {
        if kind != ResultKind::Code {
            return Err("`needs_repos` is only for a step that writes code".into());
        }
        return Ok(Block::NeedsRepos(wanted(needs, "needs_repos")?));
    }
    let result = match kind {
        ResultKind::Solution => {
            let mut solution: Solution = fields(&value)?;
            filled(&solution.text)?;
            if solution.repos.is_empty() {
                return Err("`repos` is empty: name each repository that has to change".into());
            }
            solution.repos = wanted(solution.repos, "repos")?;
            StepResult::Solution(solution)
        }
        ResultKind::Code => StepResult::Code {
            repos: done(fields::<Code>(&value)?.repos)?,
        },
        ResultKind::Text => {
            let text = fields::<Text>(&value)?.text;
            filled(&text)?;
            StepResult::Text { text }
        }
    };
    Ok(Block::Result(result))
}

fn filled(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("`text` is empty".into());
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
            (Solution, r#"{"text": "x", "repos": "api"}"#.into(), "fit"),
            (Code, r#"{"repos": [{"done": "x"}]}"#.into(), "`repo`"),
            (Code, r#"{"needs_repos": [{}]}"#.into(), "`needs_repos`"),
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
            r#"{"text": "x", "repos": [{"name": "api", "why": null}], "questions": null, "extra": 1}"#,
        );
        assert_eq!(
            read_block(&answer, ResultKind::Solution),
            Block::Result(StepResult::Solution(Solution {
                text: "x".into(),
                repos: vec![wanted("api", "")],
                questions: Vec::new(),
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
                }]
            })
        );
    }

    #[test]
    fn merges_the_same_repository() {
        let answer = block(
            r#"{"text": "x", "repos": [{"name": "api", "why": "a"}, {"name": "web"},
                {"name": " api ", "why": "b"}]}"#,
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
                }]
            })
        );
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
}
