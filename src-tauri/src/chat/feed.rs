//! A chat's feed: transcript records and live `stream-json` events become the
//! same items. The protocol is not documented as stable, so whatever is not
//! recognised is skipped.

use super::context::one_line;
use super::diff::Diff;
use crate::analysis::agent::usage;
use crate::analysis::render::to_html;
use crate::sessions::{UserRecord, plain_text, user_record};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ts_rs::TS;

/// Bytes of an action's output that are kept.
pub const OUTPUT_MAX: usize = 200 * 1024;
/// Bytes of an edit's diff that are kept: about 2000 lines on the screen.
const DIFF_MAX: usize = 64 * 1024;
const DETAIL_MAX_CHARS: usize = 200;
/// How often a growing answer is rendered.
const TEXT_EVERY: Duration = Duration::from_millis(100);

/// Start of the tool result Claude Code writes when the user says no. A
/// denial must be worded like this: a bare text is taken for a tool error.
const REJECTED: &str = "The user doesn't want to proceed with this tool use.";
const USER_SAID: &str = "the user said:\n";

/// The denial that sends a plan back with the user's comment.
pub fn send_back_message(comment: &str) -> String {
    format!(
        "{REJECTED} The tool use was rejected. To tell you how to proceed, {USER_SAID}{comment}"
    )
}

/// The denial of a permission request.
pub fn denied_message() -> String {
    format!("{REJECTED} STOP what you are doing and wait for the user to tell you how to proceed.")
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ActionStatus {
    Running,
    Done,
    Failed,
    Denied,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub multi: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Request {
    Permission {
        tool: String,
        /// The whole command, the path, or all arguments.
        detail: String,
        description: String,
        /// What "Allow in this chat" adds, such as `Bash(npm test)`; empty
        /// when Claude Code suggests no rules (an edit suggests only a mode).
        rules: Vec<String>,
    },
    Questions {
        questions: Vec<Question>,
    },
    Plan {
        html: String,
    },
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Item {
    User {
        id: String,
        text: String,
    },
    Text {
        id: String,
        /// Sanitized.
        html: String,
    },
    Action {
        id: String,
        tool: String,
        /// One line: a command, or a path relative to the task's folder.
        detail: String,
        status: ActionStatus,
        /// The file an edit changes.
        file: Option<String>,
        added: u32,
        removed: u32,
    },
    Request {
        id: String,
        request: Request,
        /// Claude waits for the answer.
        open: bool,
        answer: Option<String>,
    },
    Notice {
        id: String,
        text: String,
    },
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::User { id, .. }
            | Item::Text { id, .. }
            | Item::Action { id, .. }
            | Item::Request { id, .. }
            | Item::Notice { id, .. } => id,
        }
    }
}

/// What a click on an action shows.
#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct ActionOutput {
    pub text: Option<String>,
    /// What an edit changes; gone when it failed or was denied.
    pub diff: Option<Diff>,
}

/// Text that is still being written.
struct Growing {
    id: String,
    text: String,
    sent: Option<Instant>,
}

/// The permission modes a transcript records, as Claude Code spells them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Modes {
    /// The last one and where its record ends, in bytes.
    pub last: Option<(String, u64)>,
    /// The last one that is not Plan, what a plan was made from, and where
    /// its record ends.
    pub before_plan: Option<(String, u64)>,
}

/// Claude's last answer: what gave it and what the context held then.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// `None` when not known, as after compaction.
    pub tokens: Option<u64>,
    /// Where its record ends in the transcript, in bytes.
    pub at: u64,
}

pub struct Feed {
    pub modes: Modes,
    pub reply: Reply,
    /// Where the transcript record being read ends.
    record_end: u64,
    /// Paths inside it are shown relative.
    base: PathBuf,
    items: Vec<Item>,
    index: HashMap<String, usize>,
    /// Blocks seen of each message; a record holds one block, its position is
    /// the block's index in the stream.
    blocks: HashMap<String, u32>,
    /// `$ command` and output of each action, the diff of each edit.
    outputs: HashMap<String, ActionOutput>,
    message: String,
    growing: Option<Growing>,
}

pub(super) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

/// What a tool returned, spelled differently in the transcript and in the
/// stream.
fn tool_result(record: &Value) -> Option<&Value> {
    ["toolUseResult", "tool_use_result"]
        .iter()
        .find_map(|k| record.get(k))
}

pub(super) fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

pub(super) fn of_subagent(v: &Value) -> bool {
    v.get("parent_tool_use_id").is_some_and(|p| !p.is_null())
}

fn questions(input: &Value) -> Vec<Question> {
    let list = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned();
    let text = |v: &Value, k: &str| str_of(v, k).unwrap_or("").to_string();
    list(input, "questions")
        .unwrap_or_default()
        .iter()
        .map(|q| Question {
            question: text(q, "question"),
            header: text(q, "header"),
            multi: flag(q, "multiSelect"),
            options: list(q, "options")
                .unwrap_or_default()
                .iter()
                .map(|o| QuestionOption {
                    label: text(o, "label"),
                    description: text(o, "description"),
                })
                .collect(),
        })
        .collect()
}

/// A question or a plan, which are shown as requests and not as actions.
fn asking(tool: &str, input: &Value) -> Option<Request> {
    match tool {
        "AskUserQuestion" => Some(Request::Questions {
            questions: questions(input),
        }),
        "ExitPlanMode" => Some(Request::Plan {
            html: to_html(str_of(input, "plan").unwrap_or("")),
        }),
        _ => None,
    }
}

/// One line per question: `Which? A, B`.
pub fn answers_text(answers: &Value) -> String {
    let Some(map) = answers.as_object() else {
        return "Answered".into();
    };
    map.iter()
        .map(|(q, a)| format!("{q} {}", a.as_str().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cut(mut s: String) -> String {
    if s.len() > OUTPUT_MAX {
        let mut end = OUTPUT_MAX;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n… output cut");
    }
    s
}

impl Feed {
    pub fn new(base: &Path) -> Self {
        Feed {
            modes: Modes::default(),
            reply: Reply::default(),
            record_end: 0,
            base: base.to_path_buf(),
            items: Vec::new(),
            index: HashMap::new(),
            blocks: HashMap::new(),
            outputs: HashMap::new(),
            message: String::new(),
            growing: None,
        }
    }

    /// Takes in the complete lines of a transcript from byte `from` on, where
    /// `reader` stands. Returns where they end.
    pub fn read(&mut self, mut reader: impl BufRead, from: u64) -> u64 {
        let now = Instant::now();
        let mut done = from;
        let mut line = Vec::new();
        while let Ok(n) = reader.read_until(b'\n', &mut line) {
            if line.last() != Some(&b'\n') {
                break;
            }
            done += n as u64;
            if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                if let Some(mode) = str_of(&v, "permissionMode")
                    && !flag(&v, "isSidechain")
                {
                    self.modes.last = Some((mode.into(), done));
                    if mode != "plan" {
                        self.modes.before_plan = Some((mode.into(), done));
                    }
                }
                self.record_end = done;
                self.apply(&v, now);
            }
            line.clear();
        }
        done
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The item's place in the feed; it changes only when `remove` takes out
    /// one before it.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.index.get(id).map(|i| &self.items[*i])
    }

    pub fn output(&self, id: &str) -> ActionOutput {
        self.outputs.get(id).cloned().unwrap_or_default()
    }

    /// Keeps the edit's diff, unless it has no lines: then a click shows the
    /// output. Returns its line counts.
    fn set_diff(&mut self, id: &str, diff: Diff) -> (u32, u32) {
        let counts = diff.counts();
        let empty = diff.hunks.iter().all(|h| h.lines.is_empty());
        self.outputs.entry(id.to_string()).or_default().diff = (!empty).then(|| diff.cut(DIFF_MAX));
        counts
    }

    /// Takes the item out; whoever knows places of others must ask again.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(at) = self.index.remove(id) else {
            return false;
        };
        self.items.remove(at);
        for i in self.index.values_mut().filter(|i| **i > at) {
            *i -= 1;
        }
        true
    }

    /// Adds the item, or replaces the one with its id.
    pub fn put(&mut self, item: Item) -> Item {
        match self.index.get(item.id()) {
            Some(i) => self.items[*i] = item.clone(),
            None => {
                self.index.insert(item.id().to_string(), self.items.len());
                self.items.push(item.clone());
            }
        }
        item
    }

    /// Takes in one record or event; returns the items it changed.
    pub fn apply(&mut self, v: &Value, now: Instant) -> Vec<Item> {
        if of_subagent(v) || flag(v, "isSidechain") {
            return Vec::new();
        }
        match str_of(v, "type") {
            Some("user") => self.user(v),
            Some("assistant") => self.assistant(v),
            Some("attachment") => self.read_during_turn(v).into_iter().collect(),
            Some("stream_event") => v
                .get("event")
                .and_then(|e| self.stream(e, now))
                .into_iter()
                .collect(),
            Some("system") if str_of(v, "subtype") == Some("compact_boundary") => {
                self.reply.tokens = None;
                vec![self.notice(v, "Conversation compacted")]
            }
            _ => Vec::new(),
        }
    }

    fn notice(&mut self, v: &Value, text: &str) -> Item {
        self.put(Item::Notice {
            id: str_of(v, "uuid").unwrap_or("").to_string(),
            text: text.to_string(),
        })
    }

    fn user(&mut self, v: &Value) -> Vec<Item> {
        let Some(content) = v.pointer("/message/content") else {
            return Vec::new();
        };
        let results: Vec<&Value> = content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| str_of(b, "type") == Some("tool_result"))
            .collect();
        if !results.is_empty() {
            return results
                .into_iter()
                .filter_map(|r| self.result(v, r))
                .collect();
        }
        match user_record(v) {
            UserRecord::Typed(text) => vec![self.put(Item::User {
                id: str_of(v, "uuid").unwrap_or("").to_string(),
                text,
            })],
            UserRecord::Interrupted => vec![self.notice(v, "Stopped")],
            UserRecord::Other => Vec::new(),
        }
    }

    /// A message of the user that Claude read in the middle of a turn: the
    /// transcript has it as an attachment. Agents and finished background
    /// commands report in the same way.
    fn read_during_turn(&mut self, v: &Value) -> Option<Item> {
        let a = v.get("attachment")?;
        let by_user = str_of(a, "type") == Some("queued_command")
            && str_of(a, "commandMode") == Some("prompt")
            && !flag(a, "isMeta")
            && a.pointer("/origin/kind").is_none_or(|k| k == "human");
        let text = plain_text(a.get("prompt")?).trim().to_string();
        if !by_user || text.is_empty() {
            return None;
        }
        let id = str_of(a, "source_uuid").or(str_of(v, "uuid"))?.to_string();
        Some(self.put(Item::User { id, text }))
    }

    fn result(&mut self, record: &Value, block: &Value) -> Option<Item> {
        let id = str_of(block, "tool_use_id")?;
        let text = block.get("content").map(plain_text).unwrap_or_default();
        let error = flag(block, "is_error");
        let rejected = error && text.starts_with(REJECTED);
        let mut item = self.get(id)?.clone();
        match &mut item {
            Item::Action {
                status,
                file,
                added,
                removed,
                ..
            } => {
                *status = match (rejected, error) {
                    (true, _) => ActionStatus::Denied,
                    (_, true) => ActionStatus::Failed,
                    _ => ActionStatus::Done,
                };
                if error {
                    (*added, *removed) = (0, 0);
                } else if file.is_some()
                    && let Some(d) = tool_result(record).and_then(Diff::from_result)
                {
                    (*added, *removed) = self.set_diff(id, d);
                }
                let out = self.outputs.entry(id.to_string()).or_default();
                if error {
                    out.diff = None;
                }
                let mut all = out.text.take().unwrap_or_default();
                all.push_str(&text);
                out.text = Some(cut(all));
            }
            Item::Request {
                request,
                open,
                answer,
                ..
            } => {
                *open = false;
                *answer = Some(match request {
                    Request::Plan { .. } if !error => "Approved".into(),
                    Request::Plan { .. } => match text.split_once(USER_SAID) {
                        Some((_, comment)) => format!("Sent back: {comment}"),
                        None => "Declined".into(),
                    },
                    _ if error => "Declined".into(),
                    _ => answers_text(
                        tool_result(record)
                            .and_then(|r| r.get("answers"))
                            .unwrap_or(&Value::Null),
                    ),
                });
            }
            _ => return None,
        }
        Some(self.put(item))
    }

    fn note_reply(&mut self, v: &Value) {
        let made = v.pointer("/message/model").and_then(Value::as_str);
        // Claude Code writes some answers itself.
        let Some(made) = made.filter(|m| *m != "<synthetic>") else {
            return;
        };
        self.reply.model = Some(str_of(v, "requestedModel").unwrap_or(made).into());
        // The stream does not tell it.
        if let Some(e) = str_of(v, "effort") {
            self.reply.effort = Some(e.into());
        }
        if let Some(u) = v.pointer("/message/usage") {
            self.reply.tokens = Some(usage(u).0);
        }
        self.reply.at = self.record_end;
    }

    fn assistant(&mut self, v: &Value) -> Vec<Item> {
        self.note_reply(v);
        let (Some(msg), Some(blocks)) = (
            v.pointer("/message/id").and_then(Value::as_str),
            v.pointer("/message/content").and_then(Value::as_array),
        ) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for b in blocks {
            let n = self.blocks.entry(msg.to_string()).or_default();
            let id = format!("{msg}:{n}");
            *n += 1;
            match str_of(b, "type") {
                Some("text") => {
                    let text = str_of(b, "text").unwrap_or("");
                    if self.growing.as_ref().is_some_and(|g| g.id == id) {
                        self.growing = None;
                    }
                    // Written by Claude Code itself after an interrupted turn.
                    let filler = v.pointer("/message/model").and_then(Value::as_str)
                        == Some("<synthetic>")
                        && text == "No response requested.";
                    if !text.trim().is_empty() && !filler {
                        let html = to_html(text);
                        out.push(self.put(Item::Text { id, html }));
                    }
                }
                Some("tool_use") => out.extend(self.tool_use(b)),
                _ => {}
            }
        }
        out
    }

    fn tool_use(&mut self, block: &Value) -> Option<Item> {
        let id = str_of(block, "id")?.to_string();
        let tool = str_of(block, "name")?;
        let input = block.get("input").unwrap_or(&Value::Null);
        if let Some(request) = asking(tool, input) {
            return Some(self.put(Item::Request {
                id,
                request,
                open: false,
                answer: None,
            }));
        }
        let diff = Diff::from_call(tool, input);
        let edits = diff.is_some();
        let (added, removed) = diff.map_or((0, 0), |d| self.set_diff(&id, d));
        if let Some(cmd) = str_of(input, "command") {
            self.outputs.entry(id.clone()).or_default().text = Some(format!("$ {cmd}\n\n"));
        }
        let detail = one_line(&self.detail(input).unwrap_or_default(), DETAIL_MAX_CHARS);
        Some(self.put(Item::Action {
            id,
            tool: tool.to_string(),
            file: edits.then(|| detail.clone()),
            detail,
            status: ActionStatus::Running,
            added,
            removed,
        }))
    }

    /// The argument that tells the most about a call.
    fn detail(&self, input: &Value) -> Option<String> {
        for k in ["file_path", "notebook_path", "path"] {
            if let Some(p) = str_of(input, k) {
                let short = Path::new(p).strip_prefix(&self.base).ok();
                return Some(short.map_or(p.into(), |s| s.to_string_lossy().into_owned()));
            }
        }
        ["command", "description", "pattern", "query", "url", "skill"]
            .iter()
            .find_map(|k| str_of(input, k))
            .or_else(|| input.as_object()?.values().find_map(Value::as_str))
            .map(String::from)
    }

    fn stream(&mut self, e: &Value, now: Instant) -> Option<Item> {
        match str_of(e, "type")? {
            "message_start" => {
                self.message = e.pointer("/message/id")?.as_str()?.to_string();
                self.growing = None;
                None
            }
            "content_block_start" => {
                self.growing =
                    (e.pointer("/content_block/type")?.as_str()? == "text").then(|| Growing {
                        id: format!("{}:{}", self.message, e["index"]),
                        text: String::new(),
                        sent: None,
                    });
                None
            }
            "content_block_delta" => {
                let g = self.growing.as_mut()?;
                g.text.push_str(e.pointer("/delta/text")?.as_str()?);
                if g.sent.is_some_and(|t| now.duration_since(t) < TEXT_EVERY) {
                    return None;
                }
                g.sent = Some(now);
                let (id, html) = (g.id.clone(), to_html(&g.text));
                Some(self.put(Item::Text { id, html }))
            }
            _ => None,
        }
    }

    /// Claude waits for an answer about the call `tool_use_id`. Questions and
    /// plans are already in the feed; a permission becomes its own item.
    pub fn open_request(
        &mut self,
        tool_use_id: &str,
        tool: &str,
        input: &Value,
        description: Option<&str>,
        rules: Vec<String>,
    ) -> Item {
        let (id, request) = match (self.get(tool_use_id), asking(tool, input)) {
            (Some(Item::Request { request, .. }), _) => (tool_use_id.into(), request.clone()),
            (_, Some(request)) => (tool_use_id.into(), request),
            _ => {
                // The short form only where it says it all: any other tool may
                // have arguments the user must see before allowing it.
                let detail = match tool {
                    "Bash" => str_of(input, "command").map(String::from),
                    "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => self.detail(input),
                    _ => None,
                };
                let detail = detail
                    .unwrap_or_else(|| serde_json::to_string_pretty(input).unwrap_or_default());
                let request = Request::Permission {
                    tool: tool.to_string(),
                    detail,
                    description: description.unwrap_or("").to_string(),
                    rules,
                };
                (format!("perm:{tool_use_id}"), request)
            }
        };
        self.put(Item::Request {
            id,
            request,
            open: true,
            answer: None,
        })
    }

    /// Closes a request; `None` as the answer when nobody gave one.
    pub fn resolve(&mut self, id: &str, text: Option<&str>) -> Option<Item> {
        let mut item = self.get(id)?.clone();
        let Item::Request { open, answer, .. } = &mut item else {
            return None;
        };
        *open = false;
        *answer = text.map(String::from);
        Some(self.put(item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn feed() -> Feed {
        Feed::new(Path::new("/w/K-1"))
    }

    fn run(records: &[Value]) -> Feed {
        let mut f = feed();
        for r in records {
            f.apply(r, Instant::now());
        }
        f
    }

    #[test]
    fn remembers_what_answered_and_the_context() {
        let reply = |model: &str, sidechain: bool, usage: Value| {
            json!({"type":"assistant","isSidechain":sidechain,"requestedModel":model,"effort":"high",
                "message":{"id":"m","model":"x","content":[],"usage":usage}})
        };
        let usage = json!({"input_tokens":2,"cache_creation_input_tokens":30,
            "cache_read_input_tokens":400,"output_tokens":5000});
        let mut f = run(&[
            reply("opus", false, usage.clone()),
            reply("haiku", true, json!({"input_tokens":9})),
            json!({"type":"assistant","message":{"id":"s","model":"<synthetic>","content":[],
                "usage":{"input_tokens":0}}}),
        ]);
        assert_eq!(f.reply.model.as_deref(), Some("opus"));
        assert_eq!(f.reply.effort.as_deref(), Some("high"));
        assert_eq!(f.reply.tokens, Some(432));
        f.apply(
            &json!({"type":"system","subtype":"compact_boundary","uuid":"c"}),
            Instant::now(),
        );
        assert_eq!(f.reply.tokens, None);
        let line = format!("{}\n", reply("opus", false, usage));
        let own = r#"{"type":"assistant","message":{"id":"s","model":"<synthetic>","content":[]}}"#;
        let mut f = feed();
        f.read(format!("{line}{own}\n").as_bytes(), 0);
        // What Claude Code writes itself is no answer of the model.
        assert_eq!(f.reply.at, line.len() as u64);
    }

    fn user(id: &str, content: Value) -> Value {
        json!({"type":"user","uuid":id,"message":{"role":"user","content":content}})
    }

    fn assistant(msg: &str, block: Value) -> Value {
        json!({"type":"assistant","uuid":"a","message":{"id":msg,"model":"m","content":[block]}})
    }

    fn tool(msg: &str, id: &str, name: &str, input: Value) -> Value {
        assistant(
            msg,
            json!({"type":"tool_use","id":id,"name":name,"input":input}),
        )
    }

    fn result(id: &str, content: Value, error: bool) -> Value {
        user(
            "r",
            json!([{"type":"tool_result","tool_use_id":id,"content":content,"is_error":error}]),
        )
    }

    fn text(s: &str) -> Value {
        json!({"type":"text","text":s})
    }

    fn stream(event: Value) -> Value {
        json!({"type":"stream_event","parent_tool_use_id":null,"event":event})
    }

    fn delta(i: u32, s: &str) -> Value {
        stream(
            json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":s}}),
        )
    }

    fn action(f: &Feed, id: &str) -> (ActionStatus, String, u32, u32) {
        match f.items().iter().find(|i| i.id() == id) {
            Some(Item::Action {
                status,
                detail,
                added,
                removed,
                ..
            }) => (*status, detail.clone(), *added, *removed),
            other => panic!("not an action: {other:?}"),
        }
    }

    #[test]
    fn transcript_and_stream_give_one_feed() {
        let thinking = assistant("m1", json!({"type":"thinking","thinking":""}));
        let turn = [
            user("u1", json!("Fix it")),
            thinking,
            assistant("m1", text("I **will**")),
            tool("m1", "t1", "Bash", json!({"command":"ls"})),
            result("t1", json!("a"), false),
            assistant("m2", text("Done")),
        ];
        let file = run(&turn);

        let mut live = vec![turn[0].clone()];
        live.push(stream(
            json!({"type":"message_start","message":{"id":"m1"}}),
        ));
        live.push(turn[1].clone());
        live.push(stream(
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        ));
        live.push(delta(1, "I **wi"));
        live.push(delta(1, "ll**"));
        live.push(turn[2].clone());
        live.push(stream(json!({"type":"content_block_stop","index":1})));
        live.extend(turn[3..].iter().cloned());
        let live = run(&live);

        assert_eq!(file.items(), live.items());
        assert_eq!(file.items().len(), 4);
        assert!(
            matches!(&file.items()[1], Item::Text { id, html } if id == "m1:1" && html.contains("<strong>will</strong>"))
        );
    }

    #[test]
    fn skips_unknown_broken_and_meta_records() {
        let f = run(&[
            json!({"type":"brand-new","x":1}),
            json!([1, 2]),
            json!({"type":"user"}),
            json!({"type":"assistant","message":{"content":"?"}}),
            json!({"type":"user","uuid":"m","isMeta":true,"message":{"content":"meta"}}),
            json!({"type":"user","uuid":"c","isCompactSummary":true,"message":{"content":"sum"}}),
            user("s", json!("<local-command-stdout>x</local-command-stdout>")),
            user("n", json!("<task-notification>x</task-notification>")),
        ]);
        assert_eq!(f.items(), &[]);
        let raw = b"not json\n{\"type\":\"user\",\"uuid\":\"u\",\"message\":{\"content\":\"hi\"}}\n{\"type\":\"us";
        let mut f = feed();
        f.read(&raw[..], 0);
        assert_eq!(f.items().len(), 1);
    }

    #[test]
    fn reads_on_from_a_half_written_line() {
        let all = b"{\"type\":\"user\",\"uuid\":\"a\",\"message\":{\"content\":\"1\"}}\n{\"type\":\"user\",\"uuid\":\"b\",\"message\":{\"content\":\"2\"}}\n";
        let mut f = feed();
        let done = f.read(&all[..80], 0) as usize;
        assert_eq!((f.items().len(), all[done - 1]), (1, b'\n'));
        assert_eq!(f.read(&all[done..], done as u64) as usize, all.len());
        assert_eq!(f.items().len(), 2);
    }

    #[test]
    fn hides_subagents_keeps_their_call() {
        let mut inner = tool("m2", "t2", "Bash", json!({"command":"ls"}));
        inner["parent_tool_use_id"] = json!("t1");
        let mut side = assistant("m3", text("inner"));
        side["isSidechain"] = json!(true);
        let f = run(&[
            tool(
                "m1",
                "t1",
                "Agent",
                json!({"prompt":"long","description":"Look around"}),
            ),
            inner,
            side,
        ]);
        assert_eq!(f.items().len(), 1);
        assert_eq!(action(&f, "t1").1, "Look around");
    }

    #[test]
    fn a_message_read_during_a_turn_is_shown() {
        let record = |uuid: &str, over: Value| {
            let mut a = json!({"type": "queued_command", "commandMode": "prompt",
                "prompt": " also this ", "source_uuid": uuid});
            a.as_object_mut()
                .unwrap()
                .extend(over.as_object().unwrap().clone());
            json!({"type": "attachment", "uuid": "other", "attachment": a})
        };
        let mut f = Feed::new(Path::new("/w"));
        let now = Instant::now();
        f.apply(&record("u1", json!({})), now);
        f.apply(&record("u2", json!({"origin": {"kind": "human"}})), now);
        for skipped in [
            json!({"commandMode": "task-notification"}),
            json!({"isMeta": true}),
            json!({"origin": {"kind": "peer"}}),
            json!({"prompt": " "}),
            json!({"type": "prompt_snapshot"}),
        ] {
            assert!(f.apply(&record("x", skipped), now).is_empty());
        }
        let user = |id: &str| Item::User {
            id: id.into(),
            text: "also this".into(),
        };
        assert_eq!(f.items(), [user("u1"), user("u2")]);
    }

    #[test]
    fn slash_command_compaction_and_interrupt() {
        let f = run(&[
            user(
                "u",
                json!(
                    "<command-message>x</command-message>\n<command-name>/review</command-name>\n<command-args>all</command-args>"
                ),
            ),
            json!({"type":"system","subtype":"compact_boundary","uuid":"c"}),
            user(
                "i",
                json!([{"type":"text","text":"[Request interrupted by user for tool use]"}]),
            ),
        ]);
        assert_eq!(
            f.items(),
            &[
                Item::User {
                    id: "u".into(),
                    text: "/review all".into()
                },
                Item::Notice {
                    id: "c".into(),
                    text: "Conversation compacted".into()
                },
                Item::Notice {
                    id: "i".into(),
                    text: "Stopped".into()
                },
            ]
        );
    }

    #[test]
    fn user_text_is_not_html() {
        let f = run(&[user("u", json!("<script>alert(1)</script>"))]);
        assert_eq!(
            f.items(),
            &[Item::User {
                id: "u".into(),
                text: "<script>alert(1)</script>".into()
            }]
        );
        let f = run(&[assistant("m", text("<script>alert(1)</script>ok"))]);
        assert!(matches!(&f.items()[0], Item::Text { html, .. } if !html.contains("<script")));
    }

    #[test]
    fn counts_edit_lines_and_shortens_paths() {
        let edit = |id: &str| {
            tool(
                "m",
                id,
                "Edit",
                json!({"file_path":"/w/K-1/api/a.go","old_string":"a\nb\nc","new_string":"a\nx\ny\nc"}),
            )
        };
        let f = run(&[
            edit("t1"),
            result("t1", json!("ok"), false),
            tool(
                "m",
                "t2",
                "Write",
                json!({"file_path":"/etc/x","content":"1\n2\n"}),
            ),
            edit("t3"),
            result("t3", json!("old_string not found"), true),
            edit("t4"),
            result(
                "t4",
                json!("The user doesn't want to proceed with this tool use."),
                true,
            ),
        ]);
        assert_eq!(
            action(&f, "t1"),
            (ActionStatus::Done, "api/a.go".into(), 2, 1)
        );
        assert_eq!(
            action(&f, "t2"),
            (ActionStatus::Running, "/etc/x".into(), 2, 0)
        );
        assert_eq!(action(&f, "t3").0, ActionStatus::Failed);
        assert_eq!(action(&f, "t3").2, 0);
        assert_eq!(action(&f, "t4").0, ActionStatus::Denied);
    }

    #[test]
    fn an_edit_shows_its_patch_once_done() {
        let edit = |id: &str| {
            tool(
                "m",
                id,
                "Edit",
                json!({"file_path":"/w/K-1/a.go","old_string":"b","new_string":"B","replace_all":true}),
            )
        };
        let patch = json!({"structuredPatch":[
            {"oldStart":2,"newStart":2,"lines":["-b","+B"]},
            {"oldStart":9,"newStart":9,"lines":[" a","-b","+B"]}
        ]});
        let mut done = result("t1", json!("ok"), false);
        done["toolUseResult"] = patch.clone();
        let mut live = result("t2", json!("ok"), false);
        live["tool_use_result"] = patch;
        let mut f = run(&[edit("t1"), edit("t2"), edit("t3")]);
        let before = f.output("t1").diff.unwrap();
        assert_eq!(before.hunks[0].lines, ["-b", "+B"]);
        assert_eq!(before.hunks[0].old_start, None);

        for r in [
            done,
            live,
            result("t3", json!("old_string not found"), true),
        ] {
            f.apply(&r, Instant::now());
        }
        for id in ["t1", "t2"] {
            assert_eq!(action(&f, id).2, 2);
            let diff = f.output(id).diff.unwrap();
            assert_eq!(diff.hunks[1].new_start, Some(9));
        }
        let failed = f.output("t3");
        assert_eq!(failed.diff, None);
        assert_eq!(failed.text.as_deref(), Some("old_string not found"));
        let bash = run(&[tool("m", "t1", "Bash", json!({"command":"ls"}))]);
        assert_eq!(bash.output("t1").diff, None);
    }

    #[test]
    fn an_edit_without_lines_shows_its_output() {
        let write = |id: &str, content: &str| {
            tool(
                "m",
                id,
                "Write",
                json!({"file_path":"/w/K-1/a","content":content}),
            )
        };
        let mut same = result("t1", json!("updated"), false);
        same["toolUseResult"] = json!({"type":"update","structuredPatch":[]});
        let mut empty = result("t2", json!("created"), false);
        empty["toolUseResult"] = json!({"type":"create","content":"","structuredPatch":[]});
        let mut unshown = result("t3", json!("updated"), false);
        unshown["toolUseResult"] = json!({"structuredPatch":[]});
        let edit = tool(
            "m",
            "t3",
            "Edit",
            json!({"file_path":"/w/K-1/a","old_string":"a","new_string":"b"}),
        );
        let f = run(&[
            write("t1", "x\ny"),
            same,
            write("t2", ""),
            empty,
            edit,
            unshown,
        ]);
        assert_eq!(action(&f, "t1").2, 0);
        // An Edit's empty patch keeps what the call said.
        assert_eq!((action(&f, "t3").2, action(&f, "t3").3), (1, 1));
        assert!(f.output("t3").diff.is_some());
        for (id, text) in [("t1", "updated"), ("t2", "created")] {
            let out = f.output(id);
            assert_eq!((out.diff, out.text.as_deref()), (None, Some(text)));
        }
    }

    fn ask(id: &str) -> Value {
        tool(
            "m",
            id,
            "AskUserQuestion",
            json!({"questions":[{"question":"Which?","header":"H","multiSelect":true,
                "options":[{"label":"A","description":"first"},{"label":"B"}]}]}),
        )
    }

    #[test]
    fn questions_and_plan_from_transcript() {
        let mut answered = result("q1", json!("User has answered"), false);
        answered["toolUseResult"] = json!({"answers":{"Which?":"A, B"}});
        let f = run(&[
            ask("q1"),
            answered,
            tool("m", "p1", "ExitPlanMode", json!({"plan":"# Do"})),
            result("p1", json!(send_back_message("use hello")), true),
            tool("m", "p2", "ExitPlanMode", json!({"plan":"# Do"})),
            result("p2", json!("User has approved your plan"), false),
            ask("q2"),
        ]);
        let answers: Vec<_> = f
            .items()
            .iter()
            .map(|i| match i {
                Item::Request { answer, open, .. } => (answer.as_deref(), *open),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            answers,
            [
                (Some("Which? A, B"), false),
                (Some("Sent back: use hello"), false),
                (Some("Approved"), false),
                (None, false),
            ]
        );
        let Item::Request {
            request: Request::Questions { questions },
            ..
        } = &f.items()[0]
        else {
            panic!()
        };
        assert!(questions[0].multi);
        assert_eq!(questions[0].options[1].description, "");
    }

    #[test]
    fn opens_and_resolves_requests() {
        let mut f = run(&[
            ask("q1"),
            tool("m", "t1", "Bash", json!({"command":"make x"})),
        ]);
        assert!(matches!(
            f.open_request("q1", "AskUserQuestion", &json!({}), None, vec![]),
            Item::Request {
                open: true,
                request: Request::Questions { .. },
                ..
            }
        ));
        let p = f.open_request(
            "t1",
            "Bash",
            &json!({"command":"make x"}),
            Some("Generate"),
            vec!["Bash(make x)".into()],
        );
        assert_eq!(
            p,
            Item::Request {
                id: "perm:t1".into(),
                request: Request::Permission {
                    tool: "Bash".into(),
                    detail: "make x".into(),
                    description: "Generate".into(),
                    rules: vec!["Bash(make x)".into()],
                },
                open: true,
                answer: None,
            }
        );
        assert!(matches!(
            f.resolve("perm:t1", Some("Allowed")),
            Some(Item::Request { open: false, answer: Some(a), .. }) if a == "Allowed"
        ));
        assert_eq!(f.resolve("nope", None), None);
        assert_eq!(f.items().len(), 3);
    }

    #[test]
    fn permission_shows_the_whole_command() {
        let cmd = format!("cd x\nrm -rf {}", "y".repeat(500));
        let item = feed().open_request("t", "Bash", &json!({"command":cmd}), None, vec![]);
        assert!(matches!(
            item,
            Item::Request { request: Request::Permission { detail, .. }, .. } if detail == cmd
        ));
        // A tool without a known argument shows all of them.
        let item = feed().open_request("t", "mcp__x__y", &json!({"n":1,"s":"v"}), None, vec![]);
        assert!(matches!(
            item,
            Item::Request { request: Request::Permission { detail, .. }, .. }
                if detail.contains("\"n\": 1") && detail.contains("\"s\": \"v\"")
        ));
    }

    #[test]
    fn streams_text_at_most_every_100_ms() {
        let mut f = feed();
        let t = Instant::now();
        f.apply(
            &stream(json!({"type":"message_start","message":{"id":"m"}})),
            t,
        );
        f.apply(
            &stream(
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text"}}),
            ),
            t,
        );
        let ms = |n| t + Duration::from_millis(n);
        assert_eq!(f.apply(&delta(0, "a"), ms(0)).len(), 1);
        assert_eq!(f.apply(&delta(0, "b"), ms(50)).len(), 0);
        let changed = f.apply(&delta(0, "c"), ms(101));
        assert!(matches!(&changed[0], Item::Text { html, .. } if html.contains("abc")));
    }

    #[test]
    fn output_has_the_command_and_is_cut() {
        let f = run(&[
            tool("m", "t1", "Bash", json!({"command":"a\nb"})),
            result("t1", json!([{"type":"text","text":"out"}]), false),
            tool("m", "t2", "Read", json!({"file_path":"/x"})),
            result("t2", json!("я".repeat(OUTPUT_MAX)), false),
        ]);
        assert_eq!(f.output("t1").text.as_deref(), Some("$ a\nb\n\nout"));
        let cut = f.output("t2").text.unwrap();
        assert!(cut.len() <= OUTPUT_MAX + 32 && cut.ends_with("… output cut"));
        assert_eq!(f.output("nope"), ActionOutput::default());
    }

    #[test]
    fn injected_messages_are_not_the_users() {
        let synthetic = |id: &str, text: &str| {
            let mut v = user(id, json!([{"type":"text","text":text}]));
            v["isSynthetic"] = json!(true);
            v
        };
        let f = run(&[
            synthetic("a", "Base directory for this skill"),
            synthetic("s", "[Request interrupted by user]"),
        ]);
        assert_eq!(
            f.items(),
            &[Item::Notice {
                id: "s".into(),
                text: "Stopped".into()
            }]
        );
    }

    #[test]
    fn permission_of_an_unknown_tool_shows_all_arguments() {
        let input = json!({"command":"rm -rf build","path":"/x"});
        let detail = |tool: &str| match feed().open_request("t", tool, &input, None, vec![]) {
            Item::Request {
                request: Request::Permission { detail, .. },
                ..
            } => detail,
            other => panic!("{other:?}"),
        };
        let mcp = detail("mcp__x__run");
        assert!(mcp.contains("rm -rf build") && mcp.contains("/x"), "{mcp}");
        assert_eq!(detail("Bash"), "rm -rf build");
    }
}
