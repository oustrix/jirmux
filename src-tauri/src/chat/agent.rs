//! A chat of a pipeline's agent: what is kept about it, and what its `claude`
//! may do. The boundary of `Read` is that of the analysis.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::store::JsonMap;
use crate::analysis::agent::{
    TempFile, Tools, jira_write_rules, mcp_config, read_tools, write_temp_mcp_config,
};
use crate::pipeline::agents::{Access, McpServer};

/// Git commands no agent runs: jirmux does these itself, on the user's click.
const GIT_DENY: [&str; 4] = ["push", "fetch", "pull", "worktree"];

/// Which agent a chat belongs to, kept so that a resumed chat is started with
/// the same access.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AgentChat {
    pub key: String,
    /// The step of the pipeline.
    pub step: String,
    pub title: String,
    pub access: Access,
    /// Added to the chat's note.
    pub note: String,
    /// Used with `Read` only, see `pipeline::agents::Agent`.
    pub mcp: Vec<McpServer>,
}

/// `~/.jirmux/agent-chats.json`, by chat id.
pub type AgentChats = JsonMap<AgentChat>;

/// What an agent's access adds to the launch of its chat.
pub struct AgentLaunch {
    pub args: Vec<String>,
    /// The mode is `dontAsk`, and the chat's own `--settings` are left out.
    pub fixed_mode: bool,
    /// Git must not write the index of the user's checkouts.
    pub git_env: bool,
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
        Access::Read => read(&chat.mcp, claude_json, jira_server, repos),
        Access::Edit => Ok(edit(jira_server)),
    }
}

fn read(
    mcp: &[McpServer],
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
    let Tools { allowed, denied } = read_tools(has_cbm, jira.filter(|_| has_jira), &repos);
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
        fixed_mode: true,
        git_env: true,
        mcp_file: Some(file),
    })
}

/// A chat as the user's own, without what only the user does.
fn edit(jira_server: &str) -> AgentLaunch {
    let mut denied: Vec<String> = GIT_DENY
        .iter()
        .flat_map(|c| [format!("Bash(git {c}*)"), format!("Bash(git -C * {c}*)")])
        .collect();
    denied.extend(jira_write_rules(jira_server));
    AgentLaunch {
        args: vec!["--disallowedTools".into(), denied.join(",")],
        fixed_mode: false,
        git_env: false,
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
            step: "design".into(),
            title: "Architect".into(),
            access,
            note: "Propose one solution.".into(),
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
        assert!(l.fixed_mode && l.git_env);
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
        // Bash only for git that reads, only where the path is safe in a rule.
        let bash: Vec<_> = allowed.split(',').filter(|t| t.contains("Bash")).collect();
        assert_eq!(bash.len(), 6);
        assert!(bash.iter().all(|t| t.starts_with("Bash(git -C /r/api ")));
        let denied = value(&l, "--disallowedTools");
        assert!(denied.contains("Bash(git * --output*)"));
        assert!(denied.contains("mcp__atlassian__jira_transition_issue"));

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
            assert_eq!(servers(&l), serde_json::json!({"mcpServers": {}}));
        }
    }

    #[test]
    fn edit_cannot_push_or_write_to_jira() {
        let l = launched(Access::Edit, &[], "atlassian");
        assert!(!l.fixed_mode && !l.git_env && l.mcp_file.is_none());
        assert_eq!(l.args.len(), 2);
        let denied: Vec<_> = value(&l, "--disallowedTools").split(',').collect();
        for rule in [
            "Bash(git push*)",
            "Bash(git -C * push*)",
            "Bash(git fetch*)",
            "Bash(git -C * pull*)",
            "Bash(git -C * worktree*)",
            "mcp__atlassian__jira_transition_issue",
            "mcp__atlassian__confluence_update_page",
        ] {
            assert!(denied.contains(&rule), "{rule}");
        }
        let l = launched(Access::Edit, &[], "a,b");
        assert!(!value(&l, "--disallowedTools").contains("mcp__"));
    }

    #[test]
    fn what_is_kept_reads_back() {
        let c = chat(Access::Read, &[McpServer::Jira]);
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<AgentChat>(&json).unwrap(), c);
    }
}
