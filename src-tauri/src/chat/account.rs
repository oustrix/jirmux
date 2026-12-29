//! What Claude Code tells about itself before any chat runs: the models, the
//! user's defaults, the commands and the account's limits. It is asked by a short
//! `claude -p` that gets no message, so nothing is spent.

use super::feed::str_of;
use super::manager::NEW_SESSION;
use super::process::{ask, command};
use crate::config::{self, lock};
use crate::proc;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ts_rs::TS;

const TIMEOUT: Duration = Duration::from_secs(20);
/// How long the models and the defaults are good for.
const FRESH: Duration = Duration::from_secs(30 * 60);
/// How long the limits are, whoever told them.
const LIMITS_FRESH: Duration = Duration::from_secs(5 * 60);
const RETRY: Duration = Duration::from_secs(60);

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ModelInfo {
    /// What a chat is switched to: an alias or a full id.
    pub value: String,
    /// The full id it stands for now.
    pub id: String,
    pub name: String,
    pub description: String,
    /// Empty when the model has no effort levels.
    pub efforts: Vec<String>,
    /// One of the older models, listed apart.
    pub more: bool,
}

/// A slash command or a skill.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct CommandInfo {
    /// Without the slash.
    pub name: String,
    pub description: String,
    /// What its arguments are; may be empty.
    pub hint: String,
    pub aliases: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Limit {
    pub percent: u32,
    /// Unix seconds.
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Limits {
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
}

impl Limits {
    /// Without the windows that were over by `now`.
    fn at(self, now: i64) -> Limits {
        let on = |l: &Limit| l.resets_at.is_none_or(|at| at > now);
        Limits {
            five_hour: self.five_hour.filter(on),
            seven_day: self.seven_day.filter(on),
        }
    }

    /// What is not told stays as it was.
    fn or(self, old: Limits) -> Limits {
        Limits {
            five_hour: self.five_hour.or(old.five_hour),
            seven_day: self.seven_day.or(old.seven_day),
        }
    }
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct ClaudeInfo {
    pub models: Vec<ModelInfo>,
    /// What a chat without a choice starts with.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub commands: Vec<CommandInfo>,
    pub limits: Limits,
}

fn texts(v: &Value, key: &str) -> Vec<String> {
    let list = v.get(key).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(String::from))
        .collect()
}

/// Claude Code lists them, but they are of no use in a chat: they change the
/// look of a terminal, are internal or removed.
const HIDDEN: [&str; 6] = [
    "agents",
    "color",
    "extra-usage",
    "focus",
    "heapdump",
    "workflow-launch-exec",
];

fn command_info(v: &Value) -> Option<CommandInfo> {
    let name = str_of(v, "name")?;
    if HIDDEN.contains(&name) || NEW_SESSION.contains(&name) || name.starts_with("__") {
        return None;
    }
    let full = str_of(v, "description").unwrap_or_default();
    // Where it comes from, such as " (user)".
    let source = str_of(v, "descriptionEnding").unwrap_or_default();
    let description =
        str_of(v, "menuDescription").unwrap_or_else(|| full.strip_suffix(source).unwrap_or(full));
    Some(CommandInfo {
        name: name.into(),
        description: description.into(),
        hint: str_of(v, "argumentHint").unwrap_or_default().into(),
        aliases: texts(v, "aliases"),
    })
}

fn model_info(v: &Value) -> Option<ModelInfo> {
    let text = |k: &str| str_of(v, k).map(String::from);
    let value = text("value").filter(|v| v != "default")?;
    Some(ModelInfo {
        id: text("resolvedModel").unwrap_or_else(|| value.clone()),
        name: text("displayName").unwrap_or_else(|| value.clone()),
        description: text("description").unwrap_or_default(),
        efforts: texts(v, "supportedEffortLevels"),
        more: v.get("overflow").and_then(Value::as_bool) == Some(true),
        value,
    })
}

/// A window of `get_usage`: percent and an ISO time.
fn usage_limit(v: Option<&Value>) -> Option<Limit> {
    let v = v?;
    Some(Limit {
        percent: v.get("utilization")?.as_f64()?.round() as u32,
        resets_at: str_of(v, "resets_at")
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp()),
    })
}

/// A limit that has refused a turn, as far as Claude Code told.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejected {
    pub resets_at: Option<i64>,
    pub kind: Option<String>,
}

/// What a line of the stream says of it.
pub fn rejected(v: &Value) -> Option<Rejected> {
    if v["type"] != "rate_limit_event" {
        return None;
    }
    let info = v.get("rate_limit_info")?;
    let text = |k: &str| info.get(k).and_then(Value::as_str);
    (text("status") == Some("rejected")).then(|| Rejected {
        resets_at: info.get("resetsAt").and_then(Value::as_i64),
        kind: text("rateLimitType").map(String::from),
    })
}

/// The limits a `rate_limit_event` brings with every turn: shares of one and
/// Unix seconds.
pub fn event_limits(v: &Value) -> Option<Limits> {
    let windows = v.pointer("/rate_limit_info/unifiedWindows")?;
    let limit = |k: &str| {
        let w = windows.get(k)?;
        Some(Limit {
            percent: (w.get("utilization")?.as_f64()? * 100.0).round() as u32,
            resets_at: w.get("resetsAt").and_then(Value::as_i64),
        })
    };
    let limits = Limits {
        five_hour: limit("five_hour"),
        seven_day: limit("seven_day"),
    };
    (limits != Limits::default()).then_some(limits)
}

/// The answers to `REQUESTS`; `None` when the models are not among them.
fn parse(stdout: &[u8]) -> Option<ClaudeInfo> {
    let mut info = ClaudeInfo::default();
    for line in stdout.split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let (Some(id), Some(r)) = (
            v.pointer("/response/request_id").and_then(Value::as_str),
            v.pointer("/response/response"),
        ) else {
            continue;
        };
        match id {
            "initialize" => {
                let list = |k: &str| r.get(k).and_then(Value::as_array).into_iter().flatten();
                info.models = list("models").filter_map(model_info).collect();
                info.commands = list("commands").filter_map(command_info).collect();
            }
            "get_settings" => {
                let applied = |k: &str| r.pointer(&format!("/applied/{k}"))?.as_str();
                info.model = applied("model").map(String::from);
                info.effort = applied("effort").map(String::from);
            }
            "get_usage" => {
                let limits = r.get("rate_limits");
                let limit = |k: &str| usage_limit(limits.and_then(|l| l.get(k)));
                info.limits = Limits {
                    five_hour: limit("five_hour"),
                    seven_day: limit("seven_day"),
                };
            }
            _ => {}
        }
    }
    (!info.models.is_empty()).then_some(info)
}

const REQUESTS: [&str; 3] = ["initialize", "get_settings", "get_usage"];

/// Asks Claude Code. `env` are the user's variables for the agent.
pub fn fetch(bin: &Path, env: &BTreeMap<String, String>) -> Result<ClaudeInfo, String> {
    let args = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--settings",
        r#"{"disableAllHooks":true}"#,
    ]
    .map(String::from);
    let cmd = command(bin, &args, env, &[], &config::home_dir());
    let input: String = REQUESTS.map(|r| format!("{}\n", ask(r, r))).concat();
    let out = proc::output_of(cmd, "claude", Some(TIMEOUT), input.into_bytes())?;
    parse(&out.stdout).ok_or_else(|| {
        proc::last_line(&out.stderr).unwrap_or_else(|| "claude did not list its models".into())
    })
}

#[derive(Default)]
struct Kept {
    /// The last good answer; its limits are in `limits`.
    info: Option<ClaudeInfo>,
    asked: Option<Instant>,
    limits: Limits,
    /// When a turn told them.
    told: Option<Instant>,
    /// Why the last question failed.
    error: Option<String>,
}

impl Kept {
    /// Whether to ask (again). After a failure not at once: `claude` may take
    /// long to fail.
    fn is_old(&self) -> bool {
        let within = |at: Option<Instant>, d: Duration| at.is_some_and(|t| t.elapsed() < d);
        if self.error.is_some() {
            return !within(self.asked, RETRY);
        }
        let limits = within(self.asked, LIMITS_FRESH) || within(self.told, LIMITS_FRESH);
        !(limits && within(self.asked, FRESH))
    }

    fn answer(&self) -> Option<Result<ClaudeInfo, String>> {
        let info = self.info.clone().map(|info| {
            Ok(ClaudeInfo {
                limits: self.limits.clone().at(chrono::Utc::now().timestamp()),
                ..info
            })
        });
        info.or_else(|| self.error.clone().map(Err))
    }
}

/// The last answer, kept for a while.
#[derive(Default)]
pub struct Account {
    kept: Mutex<Kept>,
    /// Held while asking, so that several chats ask once.
    asking: Mutex<()>,
}

impl Account {
    /// What is known, even if it is old: then it is asked for again in the
    /// background, and `changed` is called. Waits only for the first answer.
    pub fn get(
        self: &Arc<Self>,
        fetch: impl FnOnce() -> Result<ClaudeInfo, String> + Send + 'static,
        changed: impl FnOnce() + Send + 'static,
    ) -> Result<ClaudeInfo, String> {
        let known = {
            let kept = lock(&self.kept);
            let known = kept.answer();
            if let (Some(known), false) = (&known, kept.is_old()) {
                return known.clone();
            }
            known
        };
        let Some(known) = known else {
            let _one = lock(&self.asking);
            return self.ask(fetch);
        };
        self.refresh(fetch, changed);
        known
    }

    /// Asks in the background however new the answer is, unless it is being
    /// asked already.
    pub fn refresh(
        self: &Arc<Self>,
        fetch: impl FnOnce() -> Result<ClaudeInfo, String> + Send + 'static,
        changed: impl FnOnce() + Send + 'static,
    ) {
        let me = self.clone();
        std::thread::spawn(move || {
            let Ok(one) = me.asking.try_lock() else {
                return;
            };
            let _ = me.ask_now(fetch);
            // Whoever hears of the change may ask again at once.
            drop(one);
            changed();
        });
    }

    /// With `asking` held: another may have asked meanwhile.
    fn ask(
        &self,
        fetch: impl FnOnce() -> Result<ClaudeInfo, String>,
    ) -> Result<ClaudeInfo, String> {
        {
            let kept = lock(&self.kept);
            if let (Some(known), false) = (kept.answer(), kept.is_old()) {
                return known;
            }
        }
        self.ask_now(fetch)
    }

    /// With `asking` held.
    fn ask_now(
        &self,
        fetch: impl FnOnce() -> Result<ClaudeInfo, String>,
    ) -> Result<ClaudeInfo, String> {
        let answer = fetch();
        let mut kept = lock(&self.kept);
        kept.asked = Some(Instant::now());
        kept.error = answer.as_ref().err().cloned();
        if let Ok(info) = answer {
            kept.limits = info.limits.clone().or(kept.limits.clone());
            kept.info = Some(info);
        }
        kept.answer().expect("just asked")
    }

    pub fn set_limits(&self, limits: Limits) {
        let mut kept = lock(&self.kept);
        kept.told = Some(Instant::now());
        kept.limits = limits.or(kept.limits.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::process::tests::fake_claude;
    use serde_json::json;

    const ANSWERS: &str = r#"{"type":"system","subtype":"status"}
{"type":"control_response","response":{"subtype":"success","request_id":"initialize","response":{"models":[{"value":"default","resolvedModel":"o5"},{"value":"opus","resolvedModel":"claude-opus-5-6","displayName":"Opus 5.6","description":"Complex","supportedEffortLevels":["low","max"]},{"value":"claude-old","overflow":true}],"commands":[{"name":"rex","description":"Drive Rex (user)","descriptionEnding":" (user)","argumentHint":"","source":"user"},{"name":"clear","description":"New session"},{"name":"__remote-workflow","description":"Internal"},{"name":"code-review","description":"Long","menuDescription":"Short","argumentHint":"[low|max]","aliases":["review"]}]}}}
not json
{"type":"control_response","response":{"subtype":"success","request_id":"get_settings","response":{"applied":{"model":"claude-opus-5-6","effort":"medium"}}}}
{"type":"control_response","response":{"subtype":"success","request_id":"get_usage","response":{"rate_limits":{"five_hour":{"utilization":25.5,"resets_at":"2026-12-22T11:20:00+00:00"},"seven_day":null}}}}"#;

    #[test]
    fn reads_the_answers() {
        let info = parse(ANSWERS.as_bytes()).unwrap();
        assert_eq!(info.models.len(), 2);
        assert_eq!(
            info.models[0],
            ModelInfo {
                value: "opus".into(),
                id: "claude-opus-5-6".into(),
                name: "Opus 5.6".into(),
                description: "Complex".into(),
                efforts: vec!["low".into(), "max".into()],
                more: false,
            }
        );
        let old = &info.models[1];
        assert_eq!(
            (&*old.id, &*old.name, old.more),
            ("claude-old", "claude-old", true)
        );
        assert_eq!(info.model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(info.effort.as_deref(), Some("medium"));
        let five = info.limits.five_hour.unwrap();
        assert_eq!((five.percent, five.resets_at), (26, Some(1_797_938_400)));
        assert_eq!(info.limits.seven_day, None);
        let command = |name: &str, description: &str, hint: &str, aliases: &[&str]| CommandInfo {
            name: name.into(),
            description: description.into(),
            hint: hint.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        };
        assert_eq!(
            info.commands,
            [
                command("rex", "Drive Rex", "", &[]),
                command("code-review", "Short", "[low|max]", &["review"]),
            ]
        );
        assert_eq!(parse(b"{}\n"), None);
    }

    #[test]
    fn reads_the_limits_of_a_turn() {
        let v = json!({"rate_limit_info": {"status": "allowed", "unifiedWindows": {
            "five_hour": {"utilization": 0.28, "resetsAt": 5}, "seven_day": {"utilization": 0.35}}}});
        let l = event_limits(&v).unwrap();
        assert_eq!(
            l.five_hour.unwrap(),
            Limit {
                percent: 28,
                resets_at: Some(5)
            }
        );
        assert_eq!(
            l.seven_day.unwrap(),
            Limit {
                percent: 35,
                resets_at: None
            }
        );
        assert_eq!(event_limits(&json!({"rate_limit_info": {}})), None);
        assert_eq!(
            event_limits(&json!({"rate_limit_info": {"unifiedWindows": {}}})),
            None
        );
    }

    #[test]
    fn asks_claude_without_a_message() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("answers"), ANSWERS).unwrap();
        let bin = fake_claude(
            dir.path(),
            r#"cat > "$OUT/in"; echo "$@" > "$OUT/args"; cat "$OUT/answers""#,
        );
        let out = dir.path().to_string_lossy().into_owned();
        let env = BTreeMap::from([("OUT".to_string(), out)]);
        assert_eq!(fetch(&bin, &env).unwrap().models.len(), 2);
        let sent = std::fs::read_to_string(dir.path().join("in")).unwrap();
        assert_eq!(sent.lines().count(), 3);
        assert!(!sent.contains(r#""type":"user""#));
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.contains("--no-session-persistence") && args.contains("disableAllHooks"));
        let broken = fake_claude(dir.path(), "echo 'not logged in' >&2; exit 1");
        assert_eq!(fetch(&broken, &env).unwrap_err(), "not logged in");
    }

    fn info(effort: &str) -> ClaudeInfo {
        ClaudeInfo {
            effort: Some(effort.into()),
            ..Default::default()
        }
    }

    fn ago(d: Duration) -> Option<Instant> {
        Instant::now().checked_sub(d)
    }

    #[test]
    fn asks_again_only_when_it_is_time() {
        let a = Arc::new(Account::default());
        let asked = || panic!("asked again");
        assert_eq!(a.get(|| Err("no".into()), || ()), Err("no".into()));
        assert_eq!(a.get(asked, || ()), Err("no".into()));
        *lock(&a.kept) = Kept::default();
        assert_eq!(a.get(|| Ok(info("low")), || ()), Ok(info("low")));
        assert_eq!(a.get(asked, || ()), Ok(info("low")));
        // Turns tell the limits, but not the models.
        lock(&a.kept).asked = ago(LIMITS_FRESH);
        assert!(lock(&a.kept).is_old());
        let limits = Limits {
            five_hour: Some(Limit {
                percent: 7,
                resets_at: None,
            }),
            seven_day: None,
        };
        a.set_limits(limits.clone());
        assert_eq!(a.get(asked, || ()).unwrap().limits, limits);
        // Neither a turn that tells one of them nor an answer without them
        // forgets the rest.
        let week = Limits {
            five_hour: None,
            seven_day: limits.five_hour.clone(),
        };
        a.set_limits(week);
        lock(&a.kept).asked = None;
        let got = a.ask(|| Ok(info("low"))).unwrap().limits;
        assert_eq!(got.five_hour, limits.five_hour);
        assert_eq!(got.seven_day, limits.five_hour);
        // A window that is over tells nothing.
        a.set_limits(Limits {
            five_hour: Some(Limit {
                percent: 81,
                resets_at: Some(1),
            }),
            seven_day: None,
        });
        let got = a.get(asked, || ()).unwrap().limits;
        assert_eq!((got.five_hour, got.seven_day), (None, limits.five_hour));
        lock(&a.kept).asked = ago(FRESH);
        assert!(lock(&a.kept).is_old());
    }

    #[test]
    fn refreshes_a_new_answer() {
        let a = Arc::new(Account::default());
        a.get(|| Ok(info("low")), || ()).unwrap();
        for answer in [Ok(info("max")), Err("no".to_string())] {
            let (tx, rx) = std::sync::mpsc::channel();
            a.refresh(move || answer, move || tx.send(()).unwrap());
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(lock(&a.kept).info, Some(info("max")));
        }
        // Being asked already: not once more.
        let _one = lock(&a.asking);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        a.refresh(|| Ok(info("again")), move || tx.send(()).unwrap());
        let told = rx.recv_timeout(Duration::from_secs(10));
        assert_eq!(told, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn an_old_answer_is_given_at_once() {
        let a = Arc::new(Account::default());
        a.get(|| Ok(info("low")), || ()).unwrap();
        for (answer, want) in [(Ok(info("max")), "max"), (Err("no".to_string()), "max")] {
            lock(&a.kept).asked = ago(FRESH);
            let before = lock(&a.kept).info.clone().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let got = a.get(move || answer, move || tx.send(()).unwrap());
            assert_eq!(got, Ok(before));
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(lock(&a.kept).info, Some(info(want)));
        }
    }
}
