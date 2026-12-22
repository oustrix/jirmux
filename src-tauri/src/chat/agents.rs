//! Which chats are open outside jirmux, by `claude agents --json`.

use crate::{launch, proc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use ts_rs::TS;

const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Elsewhere {
    /// In a terminal, which for jirmux's chats means Rex.
    Rex,
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    pid: u32,
    session_id: String,
    #[serde(default)]
    kind: String,
}

fn parse(json: &[u8], own: &[u32]) -> HashMap<String, Elsewhere> {
    // One by one: an entry of an unknown shape must not hide the others.
    let all: Vec<serde_json::Value> = serde_json::from_slice(json).unwrap_or_default();
    all.into_iter()
        .filter_map(|v| serde_json::from_value::<Agent>(v).ok())
        .filter(|a| !own.contains(&a.pid))
        .map(|a| {
            let place = match a.kind.as_str() {
                "interactive" => Elsewhere::Rex,
                _ => Elsewhere::Other,
            };
            (a.session_id, place)
        })
        .collect()
}

/// Chats live in processes other than `own`, which is asked for last: a chat
/// may start while `claude` answers. Empty when `claude` cannot tell:
/// that must not block a chat.
pub fn others(bin: &Path, own: impl FnOnce() -> Vec<u32>) -> HashMap<String, Elsewhere> {
    let mut cmd = Command::new(bin);
    cmd.args(["agents", "--json"])
        .env("PATH", launch::path_with(bin));
    proc::output(cmd, "claude", Some(TIMEOUT))
        .map(|o| parse(&o.stdout, &own()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elsewhere_ignores_own_pid_and_odd_entries() {
        let json = br#"[
            {"pid":1,"sessionId":"a","kind":"interactive","status":"idle"},
            {"pid":2,"sessionId":"b","kind":"background"},
            {"pid":3,"sessionId":"c"},
            {"pid":4,"sessionId":"own","kind":"interactive"},
            {"new":"shape"}]"#;
        let m = parse(json, &[4]);
        assert_eq!(m.len(), 3);
        assert_eq!(m["a"], Elsewhere::Rex);
        assert_eq!(m["b"], Elsewhere::Other);
        assert_eq!(m["c"], Elsewhere::Other);
        assert!(parse(b"oops", &[]).is_empty());
        assert!(others(Path::new("/nope/claude"), Vec::new).is_empty());
    }
}
