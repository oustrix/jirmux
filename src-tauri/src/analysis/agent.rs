//! Headless `claude -p` invocation for task analysis: read-only argument lists,
//! the temporary MCP config, `stream-json` parsing and the process runner.
//! This is the security boundary of the feature: the agent never gets a write tool.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::config;
use crate::launch::script;
use crate::proc::{self, kill_group};

const CBM_SERVER: &str = "codebase-memory-mcp";
// No `grep` (`-O<cmd>` runs commands) and no `branch` (creates and deletes branches).
const GIT_READ: [&str; 6] = ["log", "show", "blame", "diff", "ls-files", "rev-parse"];
const CBM_READ: [&str; 9] = [
    "search_graph",
    "trace_path",
    "get_code_snippet",
    "search_code",
    "get_architecture",
    "query_graph",
    "list_projects",
    "index_status",
    "get_file_outline",
];
const JIRA_READ: [&str; 6] = [
    "jira_get_issue",
    "jira_search",
    "jira_get_issue_development_info",
    "jira_get_issues_development_info",
    "jira_get_link_types",
    "jira_get_project_epic_hierarchy",
];
const JIRA_DENY: [&str; 24] = [
    "jira_add_comment",
    "jira_add_issues_to_sprint",
    "jira_add_watcher",
    "jira_add_worklog",
    "jira_assign_issue",
    "jira_batch_create_issues",
    "jira_batch_create_versions",
    "jira_create_customer_request",
    "jira_create_issue",
    "jira_create_issue_link",
    "jira_create_remote_issue_link",
    "jira_create_sprint",
    "jira_create_version",
    "jira_delete_issue",
    "jira_edit_comment",
    "jira_link_to_epic",
    "jira_move_issues_to_backlog",
    "jira_remove_issue_link",
    "jira_remove_watcher",
    "jira_transition_issue",
    "jira_update_issue",
    "jira_update_proforma_form_answers",
    "jira_update_sprint",
    "jira_update_version",
];
const CONFLUENCE_DENY: [&str; 15] = [
    "confluence_add_comment",
    "confluence_add_inline_comment",
    "confluence_add_label",
    "confluence_copy_page",
    "confluence_create_page",
    "confluence_create_page_from_template",
    "confluence_delete_attachment",
    "confluence_delete_page",
    "confluence_move_page",
    "confluence_reply_to_comment",
    "confluence_set_page_restrictions",
    "confluence_update_page",
    "confluence_update_page_section",
    "confluence_upload_attachment",
    "confluence_upload_attachments",
];
const CBM_DENY: [&str; 4] = [
    "index_repository",
    "delete_project",
    "manage_adr",
    "ingest_traces",
];

pub enum Step {
    /// Step 1: cheap model picks repositories, structured output.
    Select { model: String, schema: String },
    /// Step 2: deep analysis; `repos` are the directory names git may read.
    Deep { repos: Vec<String> },
}

/// Names that go into rule lists, `Bash(...)` rules and the MCP config:
/// a strict allowlist, so no wildcard, quote or separator gets through.
fn safe_rule_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn mcp_rules<'a>(server: &'a str, tools: &'a [&str]) -> impl Iterator<Item = String> + 'a {
    tools.iter().map(move |t| format!("mcp__{server}__{t}"))
}

/// The same for a repository: a name, or a path to one.
fn safe_rule_path(path: &str) -> bool {
    safe_rule_name(&path.replace('/', "."))
}

/// Rules for `--allowedTools` and `--disallowedTools`.
pub struct Tools {
    pub allowed: Vec<String>,
    pub denied: Vec<String>,
}

/// All that an agent which only reads may use: files, the code graph (`cbm`),
/// Jira, and git in `repos` (names, or absolute paths). What is not safe to
/// name in a rule is left out.
pub fn read_tools(cbm: bool, jira_server: Option<&str>, repos: &[String]) -> Tools {
    let mut allowed: Vec<String> = ["Read", "Grep", "Glob"].map(String::from).to_vec();
    let mut denied: Vec<String> = Vec::new();
    if cbm {
        allowed.extend(mcp_rules(CBM_SERVER, &CBM_READ));
        denied.extend(mcp_rules(CBM_SERVER, &CBM_DENY));
    }
    // Verified live on claude 2.1.352: quoted and split spellings
    // (`'--output=…'`, `--out"put"=…`) are denied too.
    denied.push("Bash(git * --output*)".into());
    if let Some(j) = jira_server.filter(|j| safe_rule_name(j)) {
        allowed.extend(mcp_rules(j, &JIRA_READ));
        denied.extend(jira_write_rules(j));
    }
    for r in repos.iter().filter(|r| safe_rule_path(r)) {
        for cmd in GIT_READ {
            allowed.push(format!("Bash(git -C {r} {cmd} *)"));
        }
    }
    Tools { allowed, denied }
}

/// Every tool of the server that writes to Jira or Confluence; none for a name
/// that is not safe in a rule.
pub fn jira_write_rules(server: &str) -> Vec<String> {
    if !safe_rule_name(server) {
        return Vec::new();
    }
    mcp_rules(server, &JIRA_DENY)
        .chain(mcp_rules(server, &CONFLUENCE_DENY))
        .collect()
}

/// Arguments for `claude` (without the binary name). The prompt goes last,
/// after `--`, so the variadic tool-list flags cannot swallow it.
pub fn claude_args(
    step: &Step,
    max_turns: u32,
    mcp_config: &Path,
    jira_server: Option<&str>,
    prompt: &str,
) -> Vec<String> {
    let repos: Vec<String> = match step {
        Step::Select { .. } => Vec::new(),
        Step::Deep { repos } => repos
            .iter()
            .filter(|r| safe_rule_name(r))
            .cloned()
            .collect(),
    };
    let Tools { allowed, denied } = read_tools(true, jira_server, &repos);

    let mut args: Vec<String> = [
        "-p",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--mcp-config",
    ]
    .map(String::from)
    .to_vec();
    args.push(mcp_config.to_string_lossy().into_owned());
    args.extend(["--settings".into(), "{\"disableAllHooks\":true}".into()]);
    args.extend(["--permission-mode".into(), "dontAsk".into()]);
    args.extend(["--setting-sources".into(), String::new()]);
    args.extend(["--max-turns".into(), max_turns.to_string()]);
    args.extend([
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
    ]);
    match step {
        Step::Select { model, schema } => {
            args.extend(["--model".into(), model.clone()]);
            args.extend(["--json-schema".into(), schema.clone()]);
            args.extend(["--tools".into(), "Read,Grep,Glob".into()]);
        }
        Step::Deep { .. } => args.extend(["--tools".into(), "Read,Grep,Glob,Bash".into()]),
    }
    args.extend(["--allowedTools".into(), allowed.join(",")]);
    args.extend(["--disallowedTools".into(), denied.join(",")]);
    args.extend(["--".into(), prompt.into()]);
    args
}

/// `mcp_config` with both servers.
pub fn mcp_config_json(claude_json: &str, jira_server: &str) -> (String, bool, bool) {
    mcp_config(claude_json, true, Some(jira_server))
}

/// Builds the MCP config from `~/.claude.json` contents: the code graph server
/// (update check disabled) and the Jira server, whichever are asked for and
/// exist. Returns `(json, has_codebase_memory, has_jira)`.
pub fn mcp_config(claude_json: &str, cbm: bool, jira_server: Option<&str>) -> (String, bool, bool) {
    let parsed: serde_json::Value = serde_json::from_str(claude_json).unwrap_or_default();
    let servers = parsed.get("mcpServers");
    let mut out = serde_json::Map::new();

    let cbm = servers
        .filter(|_| cbm)
        .and_then(|s| s.get(CBM_SERVER))
        .cloned();
    let has_cbm = cbm.is_some();
    if let Some(mut cbm) = cbm {
        if let Some(obj) = cbm.as_object_mut() {
            let env = obj
                .entry("env")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut();
            if let Some(env) = env {
                env.insert("CBM_DISABLE_UPDATE_CHECK".into(), "1".into());
            }
        }
        out.insert(CBM_SERVER.into(), cbm);
    }
    let jira = jira_server
        .filter(|j| safe_rule_name(j))
        .and_then(|j| Some((j, servers?.get(j)?.clone())));
    let has_jira = jira.is_some();
    if let Some((name, server)) = jira {
        out.insert(name.into(), server);
    }
    let json = serde_json::json!({ "mcpServers": out }).to_string();
    (json, has_cbm, has_jira)
}

/// Temporary file removed on drop; entries may carry secrets, hence `0600`.
pub struct TempFile(PathBuf);

impl TempFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn write_temp_mcp_config(json: &str) -> std::io::Result<TempFile> {
    let path = std::env::temp_dir().join(format!("jirmux-mcp-{}.json", uuid::Uuid::new_v4()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let file = TempFile(path);
    f.write_all(json.as_bytes())?;
    Ok(file)
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub ok: bool,
    pub subtype: String,
    pub text: String,
    pub structured: Option<serde_json::Value>,
    pub turns: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

#[derive(Debug, Clone)]
pub enum Event {
    Turn { tokens_in: u64, tokens_out: u64 },
    Result(RunResult),
}

/// Tokens of a `usage`: what was read, cached or not, and what was written.
pub(crate) fn usage(v: &serde_json::Value) -> (u64, u64) {
    let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    (
        n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
        n("output_tokens"),
    )
}

pub fn parse_line(line: &str) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match v.get("type")?.as_str()? {
        "assistant" => {
            let (tokens_in, tokens_out) = usage(v.pointer("/message/usage")?);
            Some(Event::Turn {
                tokens_in,
                tokens_out,
            })
        }
        "result" => {
            let subtype = v.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
            let is_error = v.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false);
            let (tokens_in, tokens_out) = v.get("usage").map(usage).unwrap_or((0, 0));
            Some(Event::Result(RunResult {
                ok: subtype == "success" && !is_error,
                subtype: subtype.to_string(),
                text: v
                    .get("result")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                structured: v.get("structured_output").filter(|s| !s.is_null()).cloned(),
                turns: v.get("num_turns").and_then(|n| n.as_u64()).unwrap_or(0) as u32,
                tokens_in,
                tokens_out,
            }))
        }
        _ => None,
    }
}

/// Why a run was cancelled. When it is cancelled more than once the
/// later variant wins: the user's Cancel beats the task leaving the board,
/// which beats a re-run, which beats a quit (a quit stands only for runs
/// nobody else cancelled).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum CancelReason {
    /// The app quits.
    Shutdown = 1,
    /// A manual re-run replaces the run; its key waits in the queue.
    Rerun,
    /// The task left the board.
    Board,
    /// The user pressed Cancel.
    User,
}

#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicU8>);

impl Cancel {
    pub fn cancel(&self, reason: CancelReason) {
        self.0.fetch_max(reason as u8, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }
    pub fn reason(&self) -> Option<CancelReason> {
        use CancelReason::*;
        let v = self.0.load(Ordering::SeqCst);
        [Shutdown, Rerun, Board, User]
            .into_iter()
            .find(|r| *r as u8 == v)
    }
}

/// Error when no `claude` binary is found.
pub const CLAUDE_NOT_FOUND: &str = "claude not found in PATH";

/// Keeps the agent's git from writing `.git/index` of the user's checkout:
/// `GIT_OPTIONAL_LOCKS=0` stops `git status` from taking `index.lock` to
/// refresh it; `diff.autoRefreshIndex=false` (passed as config through
/// `GIT_CONFIG_*`) stops `git diff` from refreshing and rewriting it.
pub(crate) const GIT_ENV: [(&str, &str); 4] = [
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "diff.autoRefreshIndex"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

/// How long the process may linger after the `result` event before its group is killed.
pub const GRACE: Duration = Duration::from_secs(5);

/// One `claude` run.
pub struct RunSpec<'a> {
    /// Absolute path of `claude`.
    pub bin: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    /// The user's variables, exported before `claude` starts.
    pub env: &'a BTreeMap<String, String>,
    pub timeout: Duration,
    /// See `GRACE`.
    pub grace: Duration,
    /// Appended to.
    pub log: &'a Path,
}

/// Runs `spec.bin` with its args through a login zsh (the user's profile
/// env), after checking that the binary exists. The process leads its own
/// group, which is killed as a whole: zsh, claude and the MCP servers it started.
pub fn run(
    spec: &RunSpec,
    cancel: &Cancel,
    mut on_event: impl FnMut(&Event),
) -> Result<RunResult, String> {
    let RunSpec {
        bin,
        args,
        cwd,
        env,
        timeout,
        grace,
        log,
    } = *spec;
    if !bin.is_file() {
        return Err(CLAUDE_NOT_FOUND.into());
    }
    // Appended: one analysis runs two steps into the same log, which the
    // caller truncates when the analysis starts.
    let mut log_file =
        super::store::private_file(log, false).map_err(|e| format!("Cannot write log: {e}"))?;
    let mut child = Command::new("zsh")
        .arg("-lc")
        .arg(script(bin, args, env, &GIT_ENV))
        .current_dir(cwd)
        .env("PATH", config::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Could not start zsh: {e}"))?;
    let pgid = child.id() as i32;

    let stdout = child.stdout.take().ok_or("No stdout")?;
    let (tx, rx) = mpsc::channel::<Event>();
    // Readers are never joined: a surviving grandchild may hold the pipes open.
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if !matches!(r.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                break;
            }
            let line = String::from_utf8_lossy(&buf);
            let _ = log_file.write_all(line.as_bytes());
            if let Some(ev) = parse_line(&line)
                && tx.send(ev).is_err()
            {
                break;
            }
        }
    });
    let stderr = child.stderr.take();
    let (err_tx, err_rx) = mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        let _ = err_tx.send(proc::last_line(&buf));
    });

    let deadline = Instant::now() + timeout;
    let mut result: Option<RunResult> = None;
    let mut result_at: Option<Instant> = None;
    let mut failure: Option<String> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(ev) => {
                on_event(&ev);
                if let Event::Result(r) = ev {
                    result = Some(r);
                    result_at = Some(Instant::now());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(25))
            }
        }
        if result.is_none() && cancel.is_cancelled() {
            failure = Some("Cancelled".into());
        } else if result.is_none() && Instant::now() >= deadline {
            failure = Some(format!(
                "Timed out after {} min",
                timeout.as_secs().div_ceil(60)
            ));
        } else if result_at.is_some_and(|t| t.elapsed() >= grace) {
            // Result is in hand; the lingering process is only cleaned up.
        } else if matches!(child.try_wait(), Ok(Some(_))) {
        } else {
            continue;
        }
        break;
    }
    // Whatever the exit path, nothing from the group may outlive the run.
    kill_group(pgid);
    let _ = child.wait();
    let drain_until = Instant::now() + Duration::from_millis(500);
    while let Ok(ev) = rx.recv_timeout(drain_until.saturating_duration_since(Instant::now())) {
        on_event(&ev);
        if let Event::Result(r) = ev {
            result = Some(r);
        }
    }
    let last_err = err_rx
        .recv_timeout(Duration::from_millis(200))
        .ok()
        .flatten();
    if let Some(f) = failure {
        return Err(f);
    }
    result.ok_or_else(|| last_err.unwrap_or_else(|| "claude exited without a result".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn p() -> PathBuf {
        PathBuf::from("/tmp/mcp.json")
    }

    fn select() -> Step {
        Step::Select {
            model: "sonnet".into(),
            schema: "{\"type\":\"object\"}".into(),
        }
    }

    fn deep(repos: &[&str]) -> Step {
        Step::Deep {
            repos: repos.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn arg_after<'a>(args: &'a [String], flag: &str) -> &'a str {
        let i = args.iter().position(|a| a == flag).expect(flag);
        &args[i + 1]
    }

    #[test]
    fn select_args_have_schema_no_bash() {
        let a = claude_args(&select(), 30, &p(), Some("atlassian"), "PROMPT");
        assert_eq!(arg_after(&a, "--tools"), "Read,Grep,Glob");
        assert_eq!(arg_after(&a, "--model"), "sonnet");
        assert_eq!(arg_after(&a, "--json-schema"), "{\"type\":\"object\"}");
        assert_eq!(arg_after(&a, "--max-turns"), "30");
        assert_eq!(arg_after(&a, "--output-format"), "stream-json");
        assert_eq!(a.last().unwrap(), "PROMPT");
        assert!(!arg_after(&a, "--allowedTools").contains("Bash"));
        assert!(arg_after(&a, "--allowedTools").contains("mcp__atlassian__jira_get_issue"));
        assert!(arg_after(&a, "--allowedTools").contains("mcp__codebase-memory-mcp__search_graph"));
    }

    #[test]
    fn deep_args_scope_git_to_repos() {
        let a = claude_args(&deep(&["a", "b c"]), 80, &p(), None, "P");
        assert_eq!(arg_after(&a, "--tools"), "Read,Grep,Glob,Bash");
        let allowed = arg_after(&a, "--allowedTools");
        assert!(allowed.contains("Bash(git -C a log *)"));
        assert!(allowed.contains("Bash(git -C a rev-parse *)"));
        assert!(!allowed.contains("b c"));
        assert!(!allowed.contains("Bash(git -C *)"));
        assert!(!allowed.contains("push"));
        assert!(!a.contains(&"--json-schema".to_string()));
    }

    #[test]
    fn args_always_read_only() {
        for step in [select(), deep(&["a"])] {
            let a = claude_args(&step, 5, &p(), Some("atlassian"), "P");
            assert!(a.contains(&"--strict-mcp-config".to_string()));
            assert!(a.contains(&"--no-session-persistence".to_string()));
            assert_eq!(arg_after(&a, "--settings"), "{\"disableAllHooks\":true}");
            assert_eq!(arg_after(&a, "--mcp-config"), "/tmp/mcp.json");
            assert_eq!(arg_after(&a, "--permission-mode"), "dontAsk");
            assert_eq!(arg_after(&a, "--setting-sources"), "");
            let denied = arg_after(&a, "--disallowedTools");
            assert!(denied.contains("mcp__atlassian__jira_create_issue"));
            assert!(denied.contains("mcp__atlassian__confluence_update_page"));
            assert!(denied.contains("mcp__codebase-memory-mcp__index_repository"));
            assert!(denied.contains("Bash(git * --output*)"));
            for tok in a.join(",").split(',') {
                assert!(!matches!(tok, "Write" | "Edit" | "NotebookEdit"), "{tok}");
            }
        }
    }

    #[test]
    fn no_git_rule_allows_grep_or_branch() {
        let a = claude_args(&deep(&["a"]), 5, &p(), None, "P");
        let allowed = arg_after(&a, "--allowedTools");
        assert!(!allowed.contains(" grep ") && !allowed.contains(" branch "));
    }

    #[test]
    fn unsafe_names_are_dropped_from_rules() {
        let a = claude_args(
            &deep(&["ok-1.x", "-x", "a'b", "a)b", "a,b", "é"]),
            5,
            &p(),
            None,
            "P",
        );
        let allowed = arg_after(&a, "--allowedTools");
        assert!(allowed.contains("Bash(git -C ok-1.x log *)"));
        assert_eq!(allowed.matches("git -C ").count(), 6);
        for bad in ["-x", "a'b", "a)b", "a,b", "é"] {
            assert!(!allowed.contains(&format!("-C {bad} ")), "{bad}");
        }
        for bad in ["a,evil", "a b", "x*", "-j", ""] {
            let a = claude_args(&select(), 5, &p(), Some(bad), "P");
            assert!(!a.join(" ").contains("jira_"), "{bad}");
            let (json, _, jira) = mcp_config_json(
                &format!(
                    r#"{{"mcpServers":{{"{}":{{"command":"x"}}}}}}"#,
                    bad.replace('"', "")
                ),
                bad,
            );
            assert!(!jira, "{bad}");
            assert!(!json.contains("\"command\":\"x\""));
        }
    }

    #[test]
    fn read_tools_take_absolute_paths() {
        let repos = [
            "/a/b-c", "/a/b c", "/a/$(x)", "/a,b", "/a/b)", "/a/*", "-x", "",
        ];
        let t = read_tools(false, None, &repos.map(String::from));
        let git: Vec<String> = GIT_READ
            .map(|c| format!("Bash(git -C /a/b-c {c} *)"))
            .to_vec();
        assert_eq!(t.allowed[..3], ["Read", "Grep", "Glob"]);
        assert_eq!(t.allowed[3..], git);
        assert_eq!(t.denied, ["Bash(git * --output*)"]);
        // The analysis names repositories: a path among them is not one.
        let a = claude_args(&deep(&["/a/b-c"]), 5, &p(), None, "P");
        assert!(!arg_after(&a, "--allowedTools").contains("git"));
    }

    #[test]
    fn no_jira_server_no_jira_rules() {
        let a = claude_args(&deep(&["a"]), 5, &p(), None, "P");
        assert!(!a.join(" ").contains("atlassian"));
        assert!(!arg_after(&a, "--disallowedTools").contains("jira_"));
    }

    const CLAUDE_JSON: &str = r#"{"mcpServers":{
      "codebase-memory-mcp":{"command":"/x/cbm","args":["serve"],"env":{"A":"b"}},
      "atlassian":{"command":"uvx","args":["mcp-atlassian"],"env":{"JIRA_URL":"u"}},
      "other":{"command":"nope"}}}"#;

    #[test]
    fn mcp_config_takes_two_servers_and_disables_update_check() {
        let (json, cbm, jira) = mcp_config_json(CLAUDE_JSON, "atlassian");
        assert!(cbm && jira);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let s = &v["mcpServers"];
        assert_eq!(s.as_object().unwrap().len(), 2);
        assert_eq!(
            s["codebase-memory-mcp"]["env"]["CBM_DISABLE_UPDATE_CHECK"],
            "1"
        );
        assert_eq!(s["codebase-memory-mcp"]["env"]["A"], "b");
        assert_eq!(s["atlassian"]["env"]["JIRA_URL"], "u");
    }

    #[test]
    fn mcp_config_missing_servers_reported() {
        let src = r#"{"mcpServers":{"codebase-memory-mcp":{"command":"/x/cbm"}}}"#;
        let (json, cbm, jira) = mcp_config_json(src, "atlassian");
        assert!(cbm && !jira);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["mcpServers"].get("atlassian").is_none());
        assert_eq!(
            v["mcpServers"]["codebase-memory-mcp"]["env"]["CBM_DISABLE_UPDATE_CHECK"],
            "1"
        );
        let (json, cbm, jira) = mcp_config_json("not json", "atlassian");
        assert!(!cbm && !jira);
        assert!(json.contains("mcpServers"));
    }

    #[test]
    fn temp_config_is_private_and_removed() {
        let t = write_temp_mcp_config("{}").unwrap();
        let path = t.path().to_path_buf();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(t);
        assert!(!path.exists());
    }

    #[test]
    fn strongest_cancel_reason_wins() {
        let c = Cancel::default();
        assert!(!c.is_cancelled() && c.reason().is_none());
        c.cancel(CancelReason::Shutdown);
        assert_eq!(c.reason(), Some(CancelReason::Shutdown));
        assert!(c.is_cancelled());
        // A quit only stands for runs nobody else cancelled.
        c.cancel(CancelReason::Rerun);
        assert_eq!(c.reason(), Some(CancelReason::Rerun));
        c.cancel(CancelReason::Shutdown);
        c.cancel(CancelReason::Board);
        assert_eq!(c.reason(), Some(CancelReason::Board));
        c.cancel(CancelReason::User);
        c.cancel(CancelReason::Board);
        c.cancel(CancelReason::Shutdown);
        assert_eq!(c.reason(), Some(CancelReason::User));
    }

    const ASSISTANT: &str = r#"{"type":"assistant","message":{"usage":{"input_tokens":2,"cache_creation_input_tokens":4782,"cache_read_input_tokens":0,"output_tokens":9},"content":[]}}"#;

    #[test]
    fn parse_assistant_usage_sums_cache() {
        match parse_line(ASSISTANT) {
            Some(Event::Turn {
                tokens_in,
                tokens_out,
            }) => {
                assert_eq!(tokens_in, 2 + 4782);
                assert_eq!(tokens_out, 9);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parse_result_with_structured_output() {
        let line = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":3,"result":"done","structured_output":{"repos":["a"]},"usage":{"input_tokens":1,"cache_creation_input_tokens":2,"cache_read_input_tokens":3,"output_tokens":4}}"#;
        let Some(Event::Result(r)) = parse_line(line) else {
            panic!()
        };
        assert!(r.ok);
        assert_eq!(r.subtype, "success");
        assert_eq!(r.text, "done");
        assert_eq!(r.structured.unwrap()["repos"][0], "a");
        assert_eq!((r.turns, r.tokens_in, r.tokens_out), (3, 6, 4));
        let bad = r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":9}"#;
        let Some(Event::Result(r)) = parse_line(bad) else {
            panic!()
        };
        assert!(!r.ok);
        assert_eq!(r.subtype, "error_max_turns");
        assert!(r.structured.is_none());
    }

    #[test]
    fn parse_ignores_other_lines_and_garbage() {
        assert!(parse_line(r#"{"type":"system","subtype":"init"}"#).is_none());
        assert!(parse_line("garbage").is_none());
        assert!(parse_line("").is_none());
        assert!(parse_line("{}").is_none());
    }

    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"ok","usage":{"input_tokens":1,"output_tokens":2}}"#;

    struct Fixture {
        dir: tempfile::TempDir,
        log: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("run.log");
            Self { dir, log }
        }
        fn script(&self, body: &str) -> PathBuf {
            crate::testing::script(&self.dir.path().join("fake claude.sh"), body)
        }
        fn log(&self) -> PathBuf {
            self.log.clone()
        }
        fn spec<'a>(&'a self, cmd: &'a Path, timeout: Duration, grace: Duration) -> RunSpec<'a> {
            static NO_ENV: BTreeMap<String, String> = BTreeMap::new();
            RunSpec {
                bin: cmd,
                args: &[],
                cwd: self.dir.path(),
                env: &NO_ENV,
                timeout,
                grace,
                log: &self.log,
            }
        }
        fn go(
            &self,
            cmd: &Path,
            timeout: Duration,
            cancel: &Cancel,
            events: &mut Vec<String>,
        ) -> Result<RunResult, String> {
            run(
                &self.spec(cmd, timeout, Duration::from_millis(300)),
                cancel,
                |e| {
                    events.push(match e {
                        Event::Turn { .. } => "turn".into(),
                        Event::Result(_) => "result".into(),
                    })
                },
            )
        }
    }

    #[test]
    fn run_returns_result() {
        let f = Fixture::new();
        let cmd = f.script(&format!(
            "echo 'noise'\ncat <<'EOF'\n{ASSISTANT}\n{RESULT}\nEOF"
        ));
        let mut ev = vec![];
        let r = f
            .go(&cmd, Duration::from_secs(20), &Cancel::default(), &mut ev)
            .unwrap();
        assert!(r.ok);
        assert_eq!(r.text, "ok");
        assert_eq!(ev, ["turn", "result"]);
        let log = std::fs::read_to_string(f.log()).unwrap();
        assert!(log.contains("noise") && log.contains("\"type\":\"result\""));
    }

    fn group_gone(pgid: i32) -> bool {
        for _ in 0..40 {
            if unsafe { libc::kill(-pgid, 0) } == -1 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn run_kills_group_after_result() {
        let f = Fixture::new();
        let pidfile = f.dir.path().join("pid");
        let cmd = f.script(&format!(
            "echo $$ > '{}'\necho '{RESULT}'\nsleep 600 &\nwait",
            pidfile.display()
        ));
        let start = Instant::now();
        let r = f
            .go(
                &cmd,
                Duration::from_secs(60),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap();
        assert!(r.ok);
        assert!(start.elapsed() < Duration::from_secs(8));
        let pgid: i32 = std::fs::read_to_string(pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(group_gone(pgid));
    }

    #[test]
    fn run_returns_when_child_exits_leaving_background_holder() {
        let f = Fixture::new();
        let pidfile = f.dir.path().join("pid");
        let cmd = f.script(&format!(
            "echo $$ > '{}'\necho '{RESULT}'\nsleep 600 &\nexit 0",
            pidfile.display()
        ));
        let start = Instant::now();
        let r = f
            .go(
                &cmd,
                Duration::from_secs(60),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap();
        assert!(r.ok);
        assert!(start.elapsed() < Duration::from_secs(5));
        let pgid: i32 = std::fs::read_to_string(pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(group_gone(pgid));
    }

    #[test]
    fn cancel_during_grace_keeps_result() {
        let f = Fixture::new();
        let cmd = f.script(&format!("echo '{RESULT}'\nsleep 600"));
        let cancel = Cancel::default();
        let r = run(
            &f.spec(&cmd, Duration::from_secs(60), Duration::from_millis(600)),
            &cancel,
            |e| {
                if matches!(e, Event::Result(_)) {
                    cancel.cancel(CancelReason::User);
                }
            },
        );
        assert!(r.unwrap().ok);
    }

    #[test]
    fn invalid_utf8_line_does_not_stop_parsing() {
        let f = Fixture::new();
        let cmd = f.script(&format!("printf 'bad \\377\\376 line\\n'\necho '{RESULT}'"));
        let r = f
            .go(
                &cmd,
                Duration::from_secs(20),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap();
        assert!(r.ok);
    }

    #[test]
    fn run_times_out() {
        let f = Fixture::new();
        let cmd = f.script("sleep 600");
        let start = Instant::now();
        let e = f
            .go(
                &cmd,
                Duration::from_secs(1),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap_err();
        assert!(e.starts_with("Timed out after"), "{e}");
        assert!(start.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn run_cancel() {
        let f = Fixture::new();
        let cmd = f.script("sleep 600");
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            c2.cancel(CancelReason::User);
        });
        let start = Instant::now();
        let e = f
            .go(&cmd, Duration::from_secs(60), &cancel, &mut vec![])
            .unwrap_err();
        assert_eq!(e, "Cancelled");
        assert!(start.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn exit_without_result_reports_stderr() {
        let f = Fixture::new();
        let cmd = f.script("echo 'boom' >&2\necho 'last words' >&2\nexit 3");
        let e = f
            .go(
                &cmd,
                Duration::from_secs(20),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap_err();
        assert_eq!(e, "last words");
        let cmd = f.script("exit 0");
        let e = f
            .go(
                &cmd,
                Duration::from_secs(20),
                &Cancel::default(),
                &mut vec![],
            )
            .unwrap_err();
        assert_eq!(e, "claude exited without a result");
    }

    #[test]
    fn runner_reports_missing_binary() {
        let f = Fixture::new();
        let missing = f.dir.path().join("missing-claude");
        let e = run(
            &f.spec(
                &missing,
                Duration::from_secs(20),
                Duration::from_millis(300),
            ),
            &Cancel::default(),
            |_| {},
        )
        .unwrap_err();
        assert_eq!(e, CLAUDE_NOT_FOUND);
        assert!(!f.log().exists());
    }

    #[test]
    fn script_execs_absolute_path_with_its_dir_on_path() {
        let s = script(
            Path::new("/Users/me/.nvm/versions/node/v22.1.0/bin/claude"),
            &["-p".into(), "it's".into()],
            &BTreeMap::from([
                ("A".to_string(), "1".to_string()),
                // The user's value does not win: it comes before ours.
                ("GIT_OPTIONAL_LOCKS".to_string(), "1".to_string()),
            ]),
            &GIT_ENV,
        );
        assert_eq!(
            s,
            "export A='1'; export GIT_OPTIONAL_LOCKS='1'; export GIT_OPTIONAL_LOCKS=0; \
             export GIT_CONFIG_COUNT=1; export GIT_CONFIG_KEY_0=diff.autoRefreshIndex; \
             export GIT_CONFIG_VALUE_0=false; \
             export PATH='/Users/me/.nvm/versions/node/v22.1.0/bin':\"$PATH\"; \
             exec '/Users/me/.nvm/versions/node/v22.1.0/bin/claude' '-p' 'it'\\''s'"
        );
    }

    /// Whether `git diff` over a file whose mtime changed since `git add`
    /// rewrites `.git/index` (its bytes or its mtime).
    fn diff_touches_index(git_env: &[(&str, &str)]) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .envs(git_env.iter().copied())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(dir.path().join("f"), "x\n").unwrap();
        git(&["add", "f"]);
        git(&["commit", "-qm", "c"]);
        let file = std::fs::File::options()
            .write(true)
            .open(dir.path().join("f"))
            .unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(3600);
        file.set_modified(later).unwrap();
        let index = dir.path().join(".git/index");
        let before = std::fs::read(&index).unwrap();
        let mtime = std::fs::metadata(&index).unwrap().modified().unwrap();
        // Give a rewrite a different mtime.
        std::thread::sleep(Duration::from_millis(20));
        git(&["diff"]);
        std::fs::read(&index).unwrap() != before
            || std::fs::metadata(&index).unwrap().modified().unwrap() != mtime
    }

    #[test]
    fn agent_git_diff_leaves_the_index_alone() {
        assert!(
            diff_touches_index(&[]),
            "plain git diff refreshes the index"
        );
        assert!(diff_touches_index(&[("GIT_OPTIONAL_LOCKS", "0")]));
        assert!(!diff_touches_index(&GIT_ENV));
    }

    #[test]
    fn run_sees_claude_dir_on_path() {
        let f = Fixture::new();
        let cmd = f.script(&format!(
            "case \":$PATH:\" in *':{}:'*) echo '{RESULT}';; esac",
            f.dir.path().display()
        ));
        let r = f.go(
            &cmd,
            Duration::from_secs(20),
            &Cancel::default(),
            &mut vec![],
        );
        assert!(r.unwrap().ok);
    }
}
