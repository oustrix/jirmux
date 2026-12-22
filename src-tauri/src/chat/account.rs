//! What Claude Code tells about itself before any chat runs: the models, the
//! user's defaults and the account's limits. It is asked by a short
//! `claude -p` that gets no message, so nothing is spent.

use super::feed::str_of;
use super::process::{ask, of_terminal};
use crate::config::{self, lock};
use crate::launch::script;
use crate::proc;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use ts_rs::TS;

const TIMEOUT: Duration = Duration::from_secs(20);
/// How long an answer is good for.
const FRESH: Duration = Duration::from_secs(5 * 60);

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

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct ClaudeInfo {
    pub models: Vec<ModelInfo>,
    /// What a chat without a choice starts with.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub limits: Limits,
}

fn model_info(v: &Value) -> Option<ModelInfo> {
    let text = |k: &str| str_of(v, k).map(String::from);
    let value = text("value").filter(|v| v != "default")?;
    Some(ModelInfo {
        id: text("resolvedModel").unwrap_or_else(|| value.clone()),
        name: text("displayName").unwrap_or_else(|| value.clone()),
        description: text("description").unwrap_or_default(),
        efforts: v
            .get("supportedEffortLevels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().map(String::from))
            .collect(),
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
                let models = r.get("models").and_then(Value::as_array);
                info.models = models
                    .into_iter()
                    .flatten()
                    .filter_map(model_info)
                    .collect();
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
    let mut cmd = Command::new("zsh");
    for (name, _) in std::env::vars_os() {
        if of_terminal(&name.to_string_lossy()) {
            cmd.env_remove(name);
        }
    }
    cmd.arg("-lc")
        .arg(script(bin, &args, env, &[]))
        .current_dir(config::home_dir())
        .env("PATH", config::augmented_path());
    let input: String = REQUESTS.map(|r| format!("{}\n", ask(r, r))).concat();
    let out = proc::output_of(cmd, "claude", Some(TIMEOUT), input.into_bytes())?;
    parse(&out.stdout).ok_or_else(|| {
        proc::last_line(&out.stderr).unwrap_or_else(|| "claude did not list its models".into())
    })
}

/// The last answer, kept for a while.
#[derive(Default)]
pub struct Account {
    kept: Mutex<Option<(Instant, ClaudeInfo)>>,
    /// Held while asking, so that several chats ask once.
    asking: Mutex<()>,
}

impl Account {
    fn fresh(&self) -> Option<ClaudeInfo> {
        let kept = lock(&self.kept);
        let (at, info) = kept.as_ref()?;
        (at.elapsed() < FRESH).then(|| info.clone())
    }

    /// What is kept, or what `fetch` answers. A failure is not shown while
    /// there is an older answer.
    pub fn get(
        &self,
        fetch: impl FnOnce() -> Result<ClaudeInfo, String>,
    ) -> Result<ClaudeInfo, String> {
        if let Some(info) = self.fresh() {
            return Ok(info);
        }
        let _one = lock(&self.asking);
        if let Some(info) = self.fresh() {
            return Ok(info);
        }
        let answer = fetch();
        let mut kept = lock(&self.kept);
        match answer {
            Ok(info) => {
                *kept = Some((Instant::now(), info.clone()));
                Ok(info)
            }
            Err(e) => match kept.as_ref() {
                Some((_, info)) => Ok(info.clone()),
                None => Err(e),
            },
        }
    }

    pub fn set_limits(&self, limits: &Limits) {
        if let Some((_, info)) = lock(&self.kept).as_mut() {
            info.limits = limits.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::process::tests::fake_claude;
    use serde_json::json;

    const ANSWERS: &str = r#"{"type":"system","subtype":"status"}
{"type":"control_response","response":{"subtype":"success","request_id":"initialize","response":{"models":[{"value":"default","resolvedModel":"o5"},{"value":"opus","resolvedModel":"claude-opus-5-6","displayName":"Opus 5.6","description":"Complex","supportedEffortLevels":["low","max"]},{"value":"claude-old","overflow":true}]}}}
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

    #[test]
    fn keeps_an_answer_for_a_while() {
        let a = Account::default();
        assert_eq!(a.get(|| Err("no".into())), Err("no".into()));
        let info = ClaudeInfo {
            effort: Some("low".into()),
            ..Default::default()
        };
        assert_eq!(a.get(|| Ok(info.clone())), Ok(info.clone()));
        assert_eq!(a.get(|| panic!("asked again")), Ok(info));
        let limits = Limits {
            five_hour: Some(Limit {
                percent: 7,
                resets_at: None,
            }),
            seven_day: None,
        };
        a.set_limits(&limits);
        lock(&a.kept).as_mut().unwrap().0 = Instant::now().checked_sub(FRESH).unwrap();
        // Too old, but better than nothing.
        assert_eq!(a.get(|| Err("no".into())).unwrap().limits, limits);
    }
}
