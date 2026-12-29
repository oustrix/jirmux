//! A chat of a pipeline's agent: what is kept about it, and what its `claude`
//! may do. The boundary of `Read` is that of the analysis, with the pages of
//! Confluence to read. `Commands` is the same and the agent's test commands,
//! which is no sandbox: a test runs code. `Edit` is the user's own
//! chat with a list of bans: it guards against mistakes, not against an agent
//! that tries to get around it.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store::JsonMap;
use crate::analysis::agent::{
    CONFLUENCE_DENY, JIRA_DENY, TempFile, Tools, mcp_config, read_tools, write_temp_mcp_config,
};
use crate::config::lock;
use crate::pipeline::agents::{Access, McpServer};

/// Git commands no agent runs: jirmux does these itself, on the user's click.
const GIT_DENY: [&str; 4] = ["push", "fetch", "pull", "worktree"];
/// How such a command may start. `*` also takes in what follows, so a commit
/// message with one of these words after `git -C <repo>` is refused too.
const GIT_BEFORE: [&str; 4] = ["", "-C * ", "-c * ", "--no-pager "];
/// The other ways to the same: Claude Code's own worktrees, and pull requests
/// and their comments through an MCP server.
const EDIT_DENY: [&str; 12] = [
    "Bash(git remote update*)",
    "EnterWorktree",
    "Agent(isolation:worktree)",
    "mcp__*__create_pull_request",
    "mcp__*__merge_pull_request",
    "mcp__*__decline_pull_request",
    "mcp__*__delete_branch",
    "mcp__*__add_comment",
    "mcp__*__update_pull_request",
    "mcp__*__set_review_status",
    "mcp__*__manage_comment",
    "mcp__*__manage_attachments",
];

/// What a `Read` agent may also use of the Jira server; the analysis may not.
/// Nothing that downloads files or lists people.
const CONFLUENCE_READ: [&str; 5] = [
    "confluence_search",
    "confluence_get_page",
    "confluence_get_page_children",
    "confluence_get_comments",
    "confluence_get_labels",
];

/// Which agent a chat belongs to, kept so that a resumed chat is started with
/// the same access.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AgentChat {
    pub key: String,
    pub title: String,
    pub access: Access,
    /// Added to the chat's note.
    pub note: String,
    /// Used with `Commands` only, see `pipeline::agents::Agent`.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Git that reads is for every repository of the root, not only the task's.
    #[serde(default)]
    pub all_repos: bool,
    /// Not used with `Edit`.
    pub mcp: Vec<McpServer>,
}

/// `~/.jirmux/agent-chats.json`, by chat id. What cannot be read is an error,
/// never "not an agent's": the chat would lose its boundary. Records are parsed
/// one by one, so a bad one fails its own chat only. The file is read again when
/// it has changed: another jirmux, which has the pipelines, may have made a chat
/// that would pass for the user's own here.
pub struct AgentChats {
    path: PathBuf,
    all: JsonMap<Value>,
    /// Of the file as it was read.
    stamp: Mutex<Option<(SystemTime, u64)>>,
}

impl AgentChats {
    pub fn new(path: PathBuf) -> Self {
        AgentChats {
            all: JsonMap::new(path.clone()),
            path,
            stamp: Mutex::default(),
        }
    }

    pub fn get(&self, id: &str) -> io::Result<Option<AgentChat>> {
        let _fresh = self.refresh()?;
        let chat = self.all.get(id).map(serde_json::from_value);
        Ok(chat.transpose()?)
    }

    pub fn put(&self, id: &str, chat: &AgentChat) -> io::Result<()> {
        let _fresh = self.refresh()?;
        self.all.put(id, &serde_json::to_value(chat)?)
    }

    /// Nobody else reads the file anew while the guard lives.
    fn refresh(&self) -> io::Result<MutexGuard<'_, Option<(SystemTime, u64)>>> {
        let meta = self.path.metadata().ok();
        let now = meta.and_then(|m| Some((m.modified().ok()?, m.len())));
        let mut stamp = lock(&self.stamp);
        if *stamp != now {
            self.all.forget();
            *stamp = now;
        }
        self.all.check()?;
        Ok(stamp)
    }
}

/// What an agent's access adds to the launch of its chat.
pub struct AgentLaunch {
    pub args: Vec<String>,
    /// The mode is `dontAsk` and the chat's own `--settings` are left out; and
    /// git gets `GIT_ENV`, so as not to write the index of the user's checkouts.
    pub read_only: bool,
    /// Named in `args`; has to outlive the process.
    pub mcp_file: Option<TempFile>,
}

/// `claude_json` is the text of `~/.claude.json`, `repos` the absolute paths
/// where an agent that only reads may use git.
pub fn launch(
    chat: &AgentChat,
    claude_json: &str,
    jira_server: &str,
    repos: &[PathBuf],
) -> Result<AgentLaunch, String> {
    match chat.access {
        Access::Read => read(&chat.mcp, &[], claude_json, jira_server, repos),
        Access::Commands => read(&chat.mcp, &chat.commands, claude_json, jira_server, repos),
        Access::Edit => Ok(edit()),
    }
}

/// Without `commands`, nothing but reading.
fn read(
    mcp: &[McpServer],
    commands: &[String],
    claude_json: &str,
    jira_server: &str,
    repos: &[PathBuf],
) -> Result<AgentLaunch, String> {
    let jira = mcp.contains(&McpServer::Jira).then_some(jira_server);
    let cbm = mcp.contains(&McpServer::CodebaseMemory);
    let (json, has_cbm, has_jira) = mcp_config(claude_json, cbm, jira);
    let repos: Vec<String> = repos
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    // One whose name is not safe in a rule is not there.
    let jira = jira.filter(|_| has_jira);
    let Tools {
        mut allowed,
        denied,
    } = read_tools(has_cbm, jira, &repos);
    allowed.extend(commands.iter().map(|c| format!("Bash({c})")));
    allowed.extend(commands.iter().map(|c| format!("Bash({c} *)")));
    if let Some(server) = jira {
        allowed.extend(CONFLUENCE_READ.map(|t| format!("mcp__{server}__{t}")));
    }
    let file =
        write_temp_mcp_config(&json).map_err(|e| format!("Cannot write the MCP config: {e}"))?;
    let args = [
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        &file.path().to_string_lossy(),
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--tools",
        "Read,Grep,Glob,Bash",
        "--allowedTools",
        &allowed.join(","),
        "--disallowedTools",
        &denied.join(","),
    ]
    .map(String::from)
    .to_vec();
    Ok(AgentLaunch {
        args,
        read_only: true,
        mcp_file: Some(file),
    })
}

/// A chat as the user's own, without what only the user does. The user's MCP
/// servers all load, under any name, so their tools are denied by name on every
/// server.
fn edit() -> AgentLaunch {
    let git = GIT_DENY
        .iter()
        .flat_map(|c| GIT_BEFORE.map(|before| format!("Bash(git {before}{c}*)")));
    let writes = JIRA_DENY
        .iter()
        .chain(&CONFLUENCE_DENY)
        .map(|t| format!("mcp__*__{t}"));
    let denied: Vec<String> = git
        .chain(EDIT_DENY.map(String::from))
        .chain(writes)
        .collect();
    AgentLaunch {
        args: vec!["--disallowedTools".into(), denied.join(",")],
        read_only: false,
        mcp_file: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const CLAUDE_JSON: &str = r#"{"mcpServers":{
      "codebase-memory-mcp":{"command":"/x/cbm"},
      "atlassian":{"command":"uvx","env":{"JIRA_URL":"u"}},
      "other":{"command":"nope"}}}"#;

    fn chat(access: Access, mcp: &[McpServer]) -> AgentChat {
        AgentChat {
            key: "K-1".into(),
            title: "Architect".into(),
            access,
            note: "Propose one solution.".into(),
            commands: vec!["go test".into()],
            all_repos: false,
            mcp: mcp.to_vec(),
        }
    }

    fn launched(access: Access, mcp: &[McpServer], jira: &str) -> AgentLaunch {
        let repos = ["/r/api", "/r/my api"].map(PathBuf::from);
        launch(&chat(access, mcp), CLAUDE_JSON, jira, &repos).unwrap()
    }

    /// The value of a flag that is given exactly once.
    fn value<'a>(l: &'a AgentLaunch, flag: &str) -> &'a str {
        assert_eq!(l.args.iter().filter(|a| *a == flag).count(), 1, "{flag}");
        &l.args[l.args.iter().position(|a| a == flag).unwrap() + 1]
    }

    fn servers(l: &AgentLaunch) -> serde_json::Value {
        let file = l.mcp_file.as_ref().unwrap().path();
        assert_eq!(value(l, "--mcp-config"), file.to_str().unwrap());
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn read_has_no_way_to_write() {
        let both = [McpServer::CodebaseMemory, McpServer::Jira];
        let l = launched(Access::Read, &both, "atlassian");
        assert!(l.read_only);
        assert!(l.args.iter().any(|a| a == "--strict-mcp-config"));
        assert_eq!(value(&l, "--setting-sources"), "");
        assert_eq!(value(&l, "--settings"), r#"{"disableAllHooks":true}"#);
        assert_eq!(value(&l, "--tools"), "Read,Grep,Glob,Bash");
        for tok in l.args.iter().flat_map(|a| a.split(',')) {
            let writes = ["Write", "Edit", "NotebookEdit", "AskUserQuestion"];
            assert!(!writes.contains(&tok), "{tok}");
        }
        let allowed = value(&l, "--allowedTools");
        assert!(allowed.contains("mcp__atlassian__jira_get_issue"));
        assert!(allowed.contains("mcp__codebase-memory-mcp__search_graph"));
        // Reads pages; downloads nothing, lists no people.
        let confluence: Vec<_> = allowed
            .split(',')
            .filter(|t| t.contains("confluence"))
            .collect();
        assert_eq!(
            confluence,
            [
                "mcp__atlassian__confluence_search",
                "mcp__atlassian__confluence_get_page",
                "mcp__atlassian__confluence_get_page_children",
                "mcp__atlassian__confluence_get_comments",
                "mcp__atlassian__confluence_get_labels",
            ]
        );
        // Bash only for git that reads, only where the path is safe in a rule.
        let bash: Vec<_> = allowed.split(',').filter(|t| t.contains("Bash")).collect();
        assert_eq!(bash.len(), 6);
        assert!(bash.iter().all(|t| t.starts_with("Bash(git -C /r/api ")));
        let denied = value(&l, "--disallowedTools");
        assert!(denied.contains("Bash(git * --output*)"));
        assert!(denied.contains("mcp__atlassian__jira_transition_issue"));
        assert!(denied.contains("mcp__atlassian__confluence_update_page"));

        let config = servers(&l);
        let names: Vec<_> = config["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(names, ["atlassian", "codebase-memory-mcp"]);
        let path = l.mcp_file.as_ref().unwrap().path().to_path_buf();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(l);
        assert!(!path.exists());
    }

    #[test]
    fn commands_adds_only_the_commands_to_read() {
        let [reads, runs] =
            [Access::Read, Access::Commands].map(|a| launched(a, &[McpServer::Jira], "atlassian"));
        assert!(runs.read_only);
        let allowed = |l| value(l, "--allowedTools").split(',').collect::<Vec<_>>();
        let mut added = allowed(&runs);
        added.retain(|rule| !allowed(&reads).contains(rule));
        assert_eq!(added, ["Bash(go test)", "Bash(go test *)"]);
        for flag in ["--tools", "--disallowedTools", "--settings"] {
            assert_eq!(value(&runs, flag), value(&reads, flag));
        }
    }

    #[test]
    fn a_record_of_an_older_jirmux_has_no_commands() {
        let old = r#"{"key":"K-1","title":"T","access":"read","note":"","mcp":[]}"#;
        assert!(
            serde_json::from_str::<AgentChat>(old)
                .unwrap()
                .commands
                .is_empty()
        );
    }

    #[test]
    fn read_without_servers() {
        let l = launched(Access::Read, &[], "atlassian");
        assert!(!value(&l, "--allowedTools").contains("mcp__"));
        assert_eq!(servers(&l), serde_json::json!({"mcpServers": {}}));
    }

    #[test]
    fn read_gets_only_the_servers_it_names() {
        let l = launched(Access::Read, &[McpServer::Jira], "atlassian");
        assert!(!value(&l, "--allowedTools").contains("codebase-memory"));
        assert_eq!(servers(&l)["mcpServers"].as_object().unwrap().len(), 1);
        // A server the user does not have, or whose name is not safe.
        for jira in ["absent", "a,b"] {
            let l = launched(Access::Read, &[McpServer::Jira], jira);
            assert!(!l.args.concat().contains("jira_"), "{jira}");
            assert!(!l.args.concat().contains("confluence_"), "{jira}");
            assert_eq!(servers(&l), serde_json::json!({"mcpServers": {}}));
        }
    }

    #[test]
    fn edit_cannot_push_or_write_to_jira() {
        // The bans do not depend on what the user calls the server.
        for jira in ["atlassian", "my jira", "a,b", ""] {
            let l = launched(Access::Edit, &[], jira);
            assert!(!l.read_only && l.mcp_file.is_none());
            assert_eq!(l.args.len(), 2);
            let denied: Vec<_> = value(&l, "--disallowedTools").split(',').collect();
            for c in ["push", "fetch", "pull", "worktree"] {
                for before in ["", "-C * ", "-c * ", "--no-pager "] {
                    let rule = format!("Bash(git {before}{c}*)");
                    assert!(denied.contains(&rule.as_str()), "{rule}");
                }
            }
            for tool in JIRA_DENY.iter().chain(&CONFLUENCE_DENY) {
                let rule = format!("mcp__*__{tool}");
                assert!(denied.contains(&rule.as_str()), "{rule}");
            }
            for rule in [
                "Bash(git remote update*)",
                "EnterWorktree",
                "Agent(isolation:worktree)",
                "mcp__*__create_pull_request",
                "mcp__*__merge_pull_request",
                "mcp__*__decline_pull_request",
                "mcp__*__delete_branch",
                "mcp__*__add_comment",
                "mcp__*__update_pull_request",
                "mcp__*__set_review_status",
                "mcp__*__manage_comment",
                "mcp__*__manage_attachments",
            ] {
                assert!(denied.contains(&rule), "{rule}");
            }
            // The names are whole ones: tools that read stay.
            for tool in [
                "get_pull_request",
                "list_pull_requests",
                "get_pull_request_diff",
            ] {
                let hit = |rule: &&str| {
                    let name = rule.strip_prefix("mcp__*__");
                    name.is_some_and(|name| name.contains('*') || name == tool)
                };
                assert!(!denied.iter().any(hit), "{tool}");
            }
        }
    }

    #[test]
    fn what_is_kept_reads_back() {
        let c = chat(Access::Read, &[McpServer::Jira]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-chats.json");
        AgentChats::new(path.clone()).put("c1", &c).unwrap();
        let again = AgentChats::new(path);
        assert_eq!(again.get("c1").unwrap(), Some(c));
        assert_eq!(again.get("c2").unwrap(), None);
    }

    #[test]
    fn records_of_another_jirmux_are_seen_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-chats.json");
        let [one, other] = [(); 2].map(|()| AgentChats::new(path.clone()));
        let c = chat(Access::Read, &[]);
        assert_eq!(other.get("c1").unwrap(), None);
        one.put("c1", &c).unwrap();
        assert_eq!(other.get("c1").unwrap(), Some(c.clone()));
        one.put("c2", &c).unwrap();
        other.put("c3", &c).unwrap();
        for id in ["c1", "c2", "c3"] {
            assert_eq!(one.get(id).unwrap(), Some(c.clone()), "{id}");
        }
    }

    #[test]
    fn a_record_with_the_step_it_once_had_still_loads() {
        let c = chat(Access::Read, &[]);
        let mut old = serde_json::to_value(&c).unwrap();
        old["step"] = "design".into();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-chats.json");
        std::fs::write(&path, serde_json::json!({"c1": old}).to_string()).unwrap();
        assert_eq!(AgentChats::new(path).get("c1").unwrap(), Some(c));
    }

    #[test]
    fn a_record_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-chats.json");
        let good = serde_json::to_value(chat(Access::Read, &[])).unwrap();
        let mut bad = good.clone();
        bad["access"] = "all".into();
        let all = serde_json::json!({"good": good, "bad": bad}).to_string();
        std::fs::write(&path, all).unwrap();
        let chats = AgentChats::new(path.clone());
        assert!(chats.get("bad").is_err());
        assert!(chats.get("good").unwrap().is_some());
        // A new record does not drop the bad one.
        chats.put("new", &chat(Access::Edit, &[])).unwrap();
        assert!(AgentChats::new(path.clone()).get("bad").is_err());

        std::fs::write(&path, "{").unwrap();
        let broken = AgentChats::new(path.clone());
        assert!(broken.get("good").is_err());
        assert!(broken.put("new", &chat(Access::Read, &[])).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    }
}
