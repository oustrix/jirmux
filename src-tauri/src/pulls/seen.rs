//! Pull requests that Bitbucket MCP told a task's chats about.

use crate::config::lock;
use crate::sessions::plain_text;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SeenState {
    Open,
    Merged,
    Declined,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub project: String,
    pub slug: String,
    pub id: u32,
    pub from: String,
    pub to: String,
    pub state: SeenState,
    /// Of the answer: a later one is right about the state.
    at: String,
}

type Stamp = (SystemTime, u64);

/// What each transcript told when it had this time and size.
#[derive(Default)]
pub struct SeenCache(Mutex<HashMap<PathBuf, (Stamp, Vec<Seen>)>>);

/// One entry for each pull request in `transcripts`, as last told.
pub fn read(transcripts: &[PathBuf], cache: &SeenCache) -> Vec<Seen> {
    let mut last: HashMap<(String, String, u32), Seen> = HashMap::new();
    for path in transcripts {
        let Ok(md) = path.metadata() else { continue };
        let stamp = (md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len());
        let known = lock(&cache.0)
            .get(path)
            .filter(|(s, _)| *s == stamp)
            .map(|(_, seen)| seen.clone());
        let seen = known.unwrap_or_else(|| {
            let seen = File::open(path)
                .map(|f| read_transcript(BufReader::new(f)))
                .unwrap_or_default();
            lock(&cache.0).insert(path.clone(), (stamp, seen.clone()));
            seen
        });
        for s in seen {
            let key = (s.project.to_lowercase(), s.slug.to_lowercase(), s.id);
            if last.get(&key).is_none_or(|old| old.at <= s.at) {
                last.insert(key, s);
            }
        }
    }
    last.into_values().collect()
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn read_transcript(reader: impl BufRead) -> Vec<Seen> {
    // The arguments of calls that have not been answered yet.
    let mut calls: HashMap<String, Value> = HashMap::new();
    let mut out = Vec::new();
    for raw in reader.split(b'\n') {
        let Ok(raw) = raw else { break };
        let has = |what: &[u8]| raw.windows(what.len()).any(|w| w == what);
        // Most lines are neither; parsing them would take the time.
        if !has(b"bitbucket__") && (calls.is_empty() || !has(b"tool_result")) {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let blocks = record.pointer("/message/content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            match text(block, "type") {
                Some("tool_use") if text(block, "name").is_some_and(is_about_pulls) => {
                    if let (Some(id), Some(input)) = (text(block, "id"), block.get("input")) {
                        calls.insert(id.to_string(), input.clone());
                    }
                }
                Some("tool_result") => {
                    let call = text(block, "tool_use_id").and_then(|id| calls.remove(id));
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    if let Some(input) = call.filter(|_| !failed) {
                        let answer = plain_text(block.get("content").unwrap_or(&Value::Null));
                        let at = text(&record, "timestamp").unwrap_or_default();
                        out.extend(told(&input, &answer, at));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// `mcp__<server>__create_pull_request` and the like, not their comments or
/// diffs.
fn is_about_pulls(tool: &str) -> bool {
    tool.contains("bitbucket__")
        && (tool.ends_with("_pull_request") || tool.ends_with("_pull_requests"))
}

/// Of the first link to a pull request in a text.
fn id_in_link(text: &str) -> Option<u32> {
    let (_, rest) = text.split_once("/pull-requests/")?;
    let end = rest.find(|c: char| !c.is_ascii_digit());
    rest[..end.unwrap_or(rest.len())].parse().ok()
}

/// The pull requests in an answer: one, or a list of them.
fn told(input: &Value, answer: &str, at: &str) -> Vec<Seen> {
    let answer: Value = serde_json::from_str(answer)
        .ok()
        .filter(Value::is_object)
        .or_else(|| Some(serde_json::json!({ "id": id_in_link(answer)? })))
        .unwrap_or_default();
    let one = || answer.get("pull_request").unwrap_or(&answer);
    let all = match answer.get("pull_requests").and_then(Value::as_array) {
        Some(list) => list.iter().collect(),
        None => vec![one()],
    };
    let (Some(project), Some(slug)) = (text(input, "workspace"), text(input, "repository")) else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|pr| {
            // The answer to a creation may leave out what was asked for.
            let branch = |key: &str| text(pr, key).or_else(|| text(input, key));
            Some(Seen {
                project: project.to_string(),
                slug: slug.to_string(),
                id: pr.get("id")?.as_u64()?.try_into().ok()?,
                from: branch("source_branch")?.to_string(),
                to: branch("destination_branch")?.to_string(),
                state: match text(pr, "state") {
                    Some("MERGED") => SeenState::Merged,
                    Some("DECLINED" | "SUPERSEDED") => SeenState::Declined,
                    _ => SeenState::Open,
                },
                at: at.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) fn seen(slug: &str, id: u32, from: &str, to: &str, state: SeenState) -> Seen {
    Seen {
        project: "IAAS".into(),
        slug: slug.into(),
        id,
        from: from.into(),
        to: to.into(),
        state,
        at: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, tool: &str, input: Value) -> String {
        json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": tool, "input": input}]}})
        .to_string()
    }

    fn answer(id: &str, at: &str, body: Value, error: bool) -> String {
        json!({"type": "user", "timestamp": at, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": error,
             "content": [{"type": "text", "text": body.to_string()}]}]}})
        .to_string()
    }

    fn pr(id: u32, state: &str) -> Value {
        json!({"id": id, "state": state, "source_branch": "feature/K-1", "destination_branch": "test"})
    }

    fn told_by(lines: &[String]) -> Vec<Seen> {
        read_transcript(lines.join("\n").as_bytes())
    }

    #[test]
    fn a_created_one_takes_the_branches_from_the_call() {
        let input = json!({"workspace": "IAAS", "repository": "api", "title": "t",
            "source_branch": "feature/K-1", "destination_branch": "test"});
        let got = told_by(&[
            call("1", "mcp__bitbucket__create_pull_request", input),
            answer("1", "a", json!({"id": 41, "title": "t"}), false),
        ]);
        let want = Seen {
            at: "a".into(),
            ..seen("api", 41, "feature/K-1", "test", SeenState::Open)
        };
        assert_eq!(got, [want]);
        let input = json!({"workspace": "IAAS", "repository": "api",
            "source_branch": "a", "destination_branch": "b"});
        let got = told(
            &input,
            "Created https://h/repos/api/pull-requests/42/overview",
            "",
        );
        assert_eq!(got, [seen("api", 42, "a", "b", SeenState::Open)]);
    }

    #[test]
    fn lists_are_read_and_failures_comments_and_other_tools_are_not() {
        let input = json!({"workspace": "IAAS", "repository": "api"});
        let list = json!({"pull_requests": [pr(1, "MERGED"), pr(2, "DECLINED"), pr(3, "OPEN")]});
        let got = told_by(&[
            "not json bitbucket__".into(),
            call("1", "mcp__bitbucket__list_pull_requests", input.clone()),
            answer("1", "a", list, false),
            call("2", "mcp__bitbucket__get_pull_request", input.clone()),
            answer("2", "a", pr(4, "OPEN"), true),
            call("3", "mcp__other__get_pull_request", input.clone()),
            answer("3", "a", pr(5, "OPEN"), false),
            call("4", "mcp__bitbucket__get_pull_request_diff", input),
            answer("4", "a", pr(6, "OPEN"), false),
        ]);
        let states: Vec<_> = got.iter().map(|s| (s.id, s.state)).collect();
        assert_eq!(
            states,
            [
                (1, SeenState::Merged),
                (2, SeenState::Declined),
                (3, SeenState::Open)
            ]
        );
    }

    #[test]
    fn the_last_answer_counts_and_a_grown_transcript_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SeenCache::default();
        let ask = |id: &str| {
            let input = json!({"workspace": "IAAS", "repository": "api"});
            call(id, "mcp__bitbucket__get_pull_request", input)
        };
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let newer = [ask("1"), answer("1", "2026-02", pr(1, "OPEN"), false)].join("\n");
        std::fs::write(&a, &newer).unwrap();
        let older = [ask("1"), answer("1", "2026-01", pr(1, "DECLINED"), false)].join("\n");
        std::fs::write(&b, older).unwrap();
        let paths = [a.clone(), b, dir.path().join("gone")];
        let state = || {
            let all = read(&paths, &cache);
            assert_eq!(all.len(), 1);
            all[0].state
        };
        assert_eq!(state(), SeenState::Open);
        let more = [ask("2"), answer("2", "2026-03", pr(1, "MERGED"), false)].join("\n");
        std::fs::write(&a, format!("{newer}\n{more}")).unwrap();
        assert_eq!(state(), SeenState::Merged);
    }
}
