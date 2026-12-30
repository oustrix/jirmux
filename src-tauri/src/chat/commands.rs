//! Tauri commands of the chats, and what the chats need from the app.

use super::account::{self, Account, ClaudeInfo, Limits};
use super::agent::{self, AgentChat, AgentChats};
use super::agents::{self, Elsewhere};
use super::context::{self, ChatContext, ContextInput, Work};
use super::feed::ActionOutput;
use super::manager::{
    ActiveChat, Answer, ChatError, ChatSnapshot, ChatState, ChatSummary, ChatUpdate, Host, Known,
    Launch, Manager, TurnEnd,
};
use super::model::{ModelChoice, ModelStore, SavedModel};
use super::modes::{ModeStore, SavedMode};
use super::notify::{self, OpenChat};
use super::store::RuleStore;
use crate::analysis;
use crate::commands::{
    AppState, CmdError, Shared, blocking, checked_plan, repo_from_path, safe_component,
};
use crate::config::{self, lock};
use crate::jira::Issue;
use crate::pipeline::agents::Access;
use crate::pipeline::engine::Event;
use crate::pipeline::runner::Pipelines;
use crate::worktree::{self, WorktreePlan};
use crate::{code_index, launch, menu, sessions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// How long an interrupted turn may take to end when the app quits.
const QUIT_GRACE: Duration = Duration::from_secs(2);

/// How long a chat keeps its process after the last thing that happened in it.
const IDLE: Duration = Duration::from_secs(15 * 60);
const IDLE_CHECK: Duration = Duration::from_secs(60);

/// The chats, managed by Tauri. Made before the app is, hence the late handle.
pub struct Chats {
    pub manager: Arc<Manager>,
    account: Arc<Account>,
    app: Arc<OnceLock<AppHandle>>,
    quitting: AtomicBool,
    /// The chat of a clicked notification, until the UI takes it: a click may
    /// be what started jirmux.
    clicked: Mutex<Option<OpenChat>>,
}

pub type SharedChats<'a> = State<'a, Arc<Chats>>;

struct AppHost {
    state: Arc<AppState>,
    modes: ModeStore,
    models: ModelStore,
    agents: AgentChats,
    rules: RuleStore,
    account: Arc<Account>,
    app: Arc<OnceLock<AppHandle>>,
}

/// Where Claude Code keeps the transcript of a chat run in `cwd`.
pub(crate) fn transcript_path(projects: &Path, cwd: &Path, id: &str) -> PathBuf {
    let cwd = crate::worktree::canon(cwd);
    projects
        .join(sessions::encode_project_name(&cwd))
        .join(format!("{id}.jsonl"))
}

/// What a chat is started with.
fn context_of(st: &AppState, issue: &Issue, cwd: &Path, work: Work) -> ChatContext {
    let repo_root = lock(&st.config).root();
    let task_dir = st.worktrees.path.join(&issue.key);
    let projects = sessions::projects_dir();
    let store = st.analysis.store();
    let suggested = store.load(&issue.key).map(|s| s.repos).unwrap_or_default();
    let note = context::context_note(&ContextInput {
        key: &issue.key,
        summary: &issue.summary,
        task_dir: &task_dir,
        cwd,
        repo_root: repo_root.as_deref(),
        analysis_note: analysis::analysis_note(store, &issue.key),
        suggested: &suggested,
        repos: &worktree::task_repos(&task_dir),
        projects_dir: &projects,
        work,
    });
    let user = std::fs::read_to_string(config::home_dir().join(".claude/settings.json"))
        .unwrap_or_default();
    let settings = context::memory_settings(cwd, &task_dir, repo_root.as_deref(), &projects, &user);
    ChatContext { note, settings }
}

/// Where an agent may use git that reads.
fn git_repos_of(st: &AppState, agent: &AgentChat) -> Vec<PathBuf> {
    let mut repos = repos_of(st, &agent.key);
    if agent.all_repos {
        let config = lock(&st.config).clone();
        let all = crate::commands::repos_for(&config);
        repos.extend(all.into_iter().map(|r| r.path));
        repos.sort();
        repos.dedup();
    }
    repos
}

/// The checkouts the note of the chat names: those the analysis picked, and the
/// task's worktrees.
fn repos_of(st: &AppState, key: &str) -> Vec<PathBuf> {
    let root = lock(&st.config).root();
    let picked = st.analysis.store().load(key).map(|s| s.repos);
    let picked = picked.unwrap_or_default().into_iter();
    let mut repos: Vec<PathBuf> = root
        .iter()
        .flat_map(|root| picked.clone().map(|r| root.join(r.name)))
        .collect();
    let added = worktree::task_repos(&st.worktrees.path.join(key));
    repos.extend(added.into_iter().map(|r| r.path));
    repos
}

/// The worktrees the agent of the chat may work in; `None` when no
/// run tells: it is closed, made anew, broken, or not loaded yet.
fn places_of(st: &AppState, key: &str, chat: &str) -> Option<Vec<PathBuf>> {
    let run = st.pipelines.run(key)?;
    let step = run.chat_step(chat)?;
    let places = run.places_open_to(step).into_iter();
    Some(places.map(|p| p.path).collect())
}

impl AppHost {
    /// `claude_json` is the text of `~/.claude.json`.
    fn launch_with(
        &self,
        bin: PathBuf,
        id: &str,
        agent: Option<&AgentChat>,
        claude_json: &str,
        issue: &Issue,
        cwd: &Path,
    ) -> Result<Launch, ChatError> {
        // Apart: a guard in the literal would live until its end, and
        // `context_of` locks the config too.
        let (env, jira) = {
            let config = lock(&self.state.config);
            let jira = config.analysis.jira_mcp_server.clone();
            (config.agent_env.clone(), jira)
        };
        let work = match agent.map(|a| (a.access, &a.key)) {
            None => Work::All,
            Some((Access::Read | Access::Commands, _)) => Work::Nothing,
            Some((Access::Edit, key)) => {
                places_of(&self.state, key, id).map_or(Work::Unknown, Work::In)
            }
        };
        let mut context = context_of(&self.state, issue, cwd, work);
        let agent = match agent {
            None => None,
            Some(a) => {
                context.note = format!("{}\n{}", context.note, a.note);
                let repos = git_repos_of(&self.state, a);
                let launch = agent::launch(a, claude_json, &jira, &repos);
                Some(launch.map_err(|e| ChatError::new("error", e))?)
            }
        };
        Ok(Launch {
            bin,
            env,
            context,
            agent,
        })
    }
}

impl Host for AppHost {
    fn known(&self, id: &str) -> Option<Known> {
        let meta = self.state.find_chat(id)?;
        Some(Known {
            key: self.state.worktrees.task_key(&meta.cwd)?,
            cwd: meta.cwd,
        })
    }

    fn transcript(&self, id: &str, cwd: &Path) -> Option<PathBuf> {
        let indexed = lock(&self.state.index).path_of(id);
        indexed
            .or_else(|| Some(transcript_path(&sessions::projects_dir(), cwd, id)))
            .filter(|p| p.is_file())
    }

    fn task_dir(&self, key: &str) -> PathBuf {
        self.state.worktrees.path.join(key)
    }

    fn launch(
        &self,
        id: &str,
        agent: Option<&AgentChat>,
        issue: &Issue,
        cwd: &Path,
    ) -> Result<Launch, ChatError> {
        let bin = launch::find_claude()
            .ok_or_else(|| ChatError::new("not_found", analysis::agent::CLAUDE_NOT_FOUND))?;
        let claude_json = code_index::read_claude_json(&config::home_dir());
        self.launch_with(bin, id, agent, &claude_json, issue, cwd)
    }

    fn agent(&self, id: &str) -> Result<Option<AgentChat>, ChatError> {
        self.agents.get(id).map_err(|e| {
            let why = "Cannot tell whether this chat is an agent's and what it may do";
            ChatError::new("error", format!("{why}: ~/.jirmux/agent-chats.json: {e}"))
        })
    }

    fn save_agent(&self, id: &str, chat: &AgentChat) -> Result<(), ChatError> {
        self.agents.put(id, chat).map_err(|e| {
            let what = "Could not save the agent's chat";
            ChatError::new("error", format!("{what}: ~/.jirmux/agent-chats.json: {e}"))
        })
    }

    // `chat_event` only queues.
    fn turn_started(&self, chat: &str, turn: u64) {
        let started = Event::TurnStarted {
            chat: chat.into(),
            turn,
        };
        self.state.pipelines.chat_event(chat, started);
    }

    fn turn_ended(&self, end: TurnEnd) {
        let chat = end.chat.clone();
        self.state
            .pipelines
            .chat_event(&chat, Event::TurnEnded(end));
    }

    fn saved_mode(&self, id: &str) -> Option<SavedMode> {
        self.modes.get(id)
    }

    fn save_mode(&self, id: &str, mode: &SavedMode) -> Result<(), ChatError> {
        self.modes.put(id, mode).map_err(|e| {
            let what = "Could not save the chat's mode";
            ChatError::new("error", format!("{what}: ~/.jirmux/chat-modes.json: {e}"))
        })
    }

    fn saved_model(&self, id: &str) -> Option<SavedModel> {
        self.models.get(id)
    }

    fn save_model(&self, id: &str, model: &SavedModel) {
        // Best effort, like the mode.
        let _ = self.models.put(id, model);
    }

    fn saved_rules(&self, id: &str) -> Vec<String> {
        self.rules.get(id).unwrap_or_default()
    }

    fn save_rules(&self, id: &str, rules: &[String]) {
        // Best effort: without them Claude asks again after a restart.
        let _ = self.rules.put(id, &rules.to_vec());
    }

    fn limits(&self, limits: Limits) {
        self.account.set_limits(limits);
        if let Some(app) = self.app.get() {
            let _ = app.emit("claude-info-changed", ());
        }
    }

    fn hide(&self, id: &str) -> Result<(), ChatError> {
        self.state
            .hidden_chats
            .put(id, &())
            .map_err(|e| ChatError::new("error", format!("Could not delete the chat: {e}")))
    }

    fn emit(&self, update: &ChatUpdate) {
        if let Some(app) = self.app.get() {
            let _ = app.emit("chat-update", update);
        }
    }

    fn title(&self, id: &str, key: &str) -> Option<String> {
        sessions::chat_title(&self.state.find_chat(id)?, key)
    }

    fn notify(&self, chat: &ActiveChat) {
        notify::show(chat);
    }
}

/// Whether quitting has to be confirmed first.
fn must_ask(busy: usize, confirmed: bool) -> bool {
    busy > 0 && !confirmed
}

impl Chats {
    pub fn new(state: Arc<AppState>) -> Self {
        let app = Arc::new(OnceLock::new());
        let account = Arc::new(Account::default());
        let host = AppHost {
            state,
            modes: ModeStore::new(config::home_dir().join(".jirmux/chat-modes.json")),
            models: ModelStore::new(config::home_dir().join(".jirmux/chat-models.json")),
            agents: AgentChats::new(config::home_dir().join(".jirmux/agent-chats.json")),
            rules: RuleStore::new(config::home_dir().join(".jirmux/chat-rules.json")),
            account: account.clone(),
            app: app.clone(),
        };
        Chats {
            manager: Arc::new(Manager::new(Arc::new(host))),
            account,
            app,
            quitting: AtomicBool::new(false),
            clicked: Mutex::default(),
        }
    }

    pub fn set_app(&self, app: AppHandle) {
        notify::init(&app);
        let _ = self.app.set(app);
        let manager = Arc::downgrade(&self.manager);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(IDLE_CHECK);
                let Some(m) = manager.upgrade() else { return };
                m.stop_idle(IDLE);
            }
        });
    }

    /// A notification was clicked.
    pub fn clicked(&self, chat: OpenChat) {
        *lock(&self.clicked) = Some(chat);
        if let Some(app) = self.app.get() {
            let _ = app.emit("open-chat", ());
        }
    }

    /// True when the app may quit now; otherwise the UI is told to ask.
    pub fn may_quit(&self) -> bool {
        let busy = self.manager.unfinished();
        if !must_ask(busy, self.quitting.load(Ordering::SeqCst)) {
            return true;
        }
        if let Some(app) = self.app.get() {
            menu::raise_window(app);
            let _ = app.emit("quit-requested", busy);
        }
        false
    }

    pub fn shutdown(&self) {
        self.manager.shutdown(QUIT_GRACE);
    }
}

/// Refuses a chat that is open in another process.
fn check_elsewhere(open: &HashMap<String, Elsewhere>, id: &str) -> Result<(), CmdError> {
    let place = match open.get(id) {
        None => return Ok(()),
        Some(Elsewhere::Terminal) => "in a terminal",
        Some(Elsewhere::Other) => "elsewhere",
    };
    Err(CmdError::new(
        "open_elsewhere",
        format!("This chat is open {place}"),
    ))
}

fn elsewhere(m: &Manager) -> HashMap<String, Elsewhere> {
    launch::find_claude()
        .map(|bin| agents::others(&bin, || m.pids()))
        .unwrap_or_default()
}

/// Before anything that may start a process for the chat. `anyway`: the user
/// agreed to write to a chat that is open elsewhere.
pub(crate) fn check_start(m: &Manager, id: &str, anyway: bool) -> Result<(), CmdError> {
    if anyway || m.is_running(id) {
        return Ok(());
    }
    check_elsewhere(&elsewhere(m), id)
}

#[tauri::command]
pub async fn list_chats(
    state: Shared<'_>,
    chats: SharedChats<'_>,
    key: String,
) -> Result<Vec<ChatSummary>, CmdError> {
    let (st, m) = (state.inner().clone(), chats.manager.clone());
    blocking(move || {
        let indexed = st
            .chats_of(&key)
            .into_iter()
            .map(|s| ChatSummary {
                title: sessions::chat_title(&s, &key),
                id: s.id,
                last_activity: s.last_activity,
                user_messages: s.user_messages,
                state: ChatState::NotRunning,
            })
            .collect();
        Ok(m.list(&key, indexed))
    })
    .await
}

/// Chats open in processes that are not jirmux's.
#[tauri::command]
pub async fn chats_elsewhere(
    chats: SharedChats<'_>,
) -> Result<HashMap<String, Elsewhere>, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(elsewhere(&m))).await
}

#[tauri::command]
pub async fn get_chat(
    chats: SharedChats<'_>,
    id: String,
    limit: usize,
) -> Result<ChatSnapshot, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.snapshot(&id, limit)?)).await
}

/// Returns the id of the task's empty chat. Nothing is started.
#[tauri::command]
pub async fn new_chat(chats: SharedChats<'_>, key: String) -> Result<String, CmdError> {
    let m = chats.manager.clone();
    blocking(move || {
        safe_component(&key)?;
        Ok(m.create(&key))
    })
    .await
}

#[tauri::command]
pub async fn send_chat_message(
    chats: SharedChats<'_>,
    id: String,
    issue: Issue,
    text: String,
    anyway: bool,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || {
        safe_component(&issue.key)?;
        check_start(&m, &id, anyway)?;
        Ok(m.send(&id, &issue, &text)?)
    })
    .await
}

/// Sends the messages Claude Code gave back.
#[tauri::command]
pub async fn send_held_messages(
    chats: SharedChats<'_>,
    id: String,
    issue: Issue,
    anyway: bool,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || {
        safe_component(&issue.key)?;
        check_start(&m, &id, anyway)?;
        Ok(m.send_held(&id, &issue)?)
    })
    .await
}

/// Takes back a message Claude has not read yet.
#[tauri::command]
pub async fn unqueue_chat_message(
    chats: SharedChats<'_>,
    id: String,
    message_id: String,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.unqueue(&id, &message_id)?)).await
}

#[tauri::command]
pub async fn answer_chat_request(
    chats: SharedChats<'_>,
    id: String,
    request_id: String,
    answer: Answer,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.answer(&id, &request_id, answer)?)).await
}

#[tauri::command]
pub async fn set_chat_mode(
    chats: SharedChats<'_>,
    id: String,
    mode: String,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.set_mode(&id, &mode)?)).await
}

/// What is left out stays as it is.
#[tauri::command]
pub async fn set_chat_model(
    chats: SharedChats<'_>,
    id: String,
    model: Option<String>,
    effort: Option<String>,
) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.set_model(&id, ModelChoice { model, effort })?)).await
}

/// Asks Claude Code about itself, with the user's variables.
fn fetch_info(st: &AppState) -> Result<ClaudeInfo, String> {
    let bin = launch::find_claude().ok_or(analysis::agent::CLAUDE_NOT_FOUND)?;
    let env = lock(&st.config).agent_env.clone();
    account::fetch(&bin, &env)
}

fn info_changed(app: AppHandle) -> impl FnOnce() + Send + 'static {
    move || drop(app.emit("claude-info-changed", ()))
}

/// The models, the user's defaults, the commands and the account's limits.
/// Newer ones are announced by `claude-info-changed`.
#[tauri::command]
pub async fn get_claude_info(
    app: AppHandle,
    state: Shared<'_>,
    chats: SharedChats<'_>,
) -> Result<ClaudeInfo, CmdError> {
    let (st, account) = (state.inner().clone(), chats.account.clone());
    blocking(move || {
        account
            .get(move || fetch_info(&st), info_changed(app))
            .map_err(|e| CmdError::new("error", e))
    })
    .await
}

/// Asks for them again now; `claude-info-changed` tells when it is done.
#[tauri::command]
pub fn refresh_claude_info(app: AppHandle, state: Shared<'_>, chats: SharedChats<'_>) {
    let st = state.inner().clone();
    chats
        .account
        .refresh(move || fetch_info(&st), info_changed(app));
}

#[tauri::command]
pub async fn stop_chat(chats: SharedChats<'_>, id: String) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || {
        m.stop(&id)?;
        Ok(())
    })
    .await
}

/// The step of a pipeline the chat may belong to is told, once it is gone.
fn delete(m: &Manager, pipelines: &Pipelines, id: String) -> Result<(), ChatError> {
    m.delete(&id)?;
    pipelines.chat_event(&id, Event::ChatGone { chat: id.clone() });
    Ok(())
}

/// Hides the chat from jirmux for good; Claude Code keeps its transcript.
#[tauri::command]
pub async fn delete_chat(
    app: AppHandle,
    state: Shared<'_>,
    chats: SharedChats<'_>,
    id: String,
) -> Result<(), CmdError> {
    let (st, m) = (state.inner().clone(), chats.manager.clone());
    blocking(move || {
        delete(&m, &st.pipelines, id)?;
        // The board's chat counts.
        let _ = app.emit("sessions-changed", ());
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn dismiss_chat_error(chats: SharedChats<'_>, id: String) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.dismiss_error(&id)?)).await
}

#[tauri::command]
pub async fn chat_action_output(
    chats: SharedChats<'_>,
    id: String,
    action_id: String,
) -> Result<ActionOutput, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.output(&id, &action_id)?)).await
}

#[tauri::command]
pub async fn create_worktree(
    key: String,
    repo_path: String,
    base: Option<String>,
    expected_plan: WorktreePlan,
) -> Result<(), CmdError> {
    blocking(move || {
        let repo = repo_from_path(&repo_path)?;
        let plan = checked_plan(&repo, &key, &config::worktrees_root(), &expected_plan)?;
        worktree::create(&repo, &plan, base.as_deref())?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn active_chats(chats: SharedChats<'_>) -> Result<Vec<ActiveChat>, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.active())).await
}

/// The chat of the notification clicked last, once.
#[tauri::command]
pub fn take_open_chat(chats: SharedChats<'_>) -> Option<OpenChat> {
    lock(&chats.clicked).take()
}

/// `id`: the chat on screen while the window has the focus.
#[tauri::command]
pub async fn watch_chat(chats: SharedChats<'_>, id: Option<String>) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || {
        m.watch(id.as_deref());
        Ok(())
    })
    .await
}

/// How many chats a quit would interrupt, or lose messages of.
#[tauri::command]
pub async fn busy_chats(chats: SharedChats<'_>) -> Result<usize, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.unfinished())).await
}

/// Quits after the user agreed to interrupt the running chats.
#[tauri::command]
pub fn quit(app: AppHandle, chats: SharedChats<'_>) {
    chats.quitting.store(true, Ordering::SeqCst);
    app.exit(0);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::analysis::store::AnalysisState;
    use crate::chat::store::JsonMap;
    use crate::pipeline::agents::McpServer;

    #[test]
    fn names_where_a_chat_is_open() {
        let open = HashMap::from([
            ("a".to_string(), Elsewhere::Terminal),
            ("b".to_string(), Elsewhere::Other),
        ]);
        let e = check_elsewhere(&open, "a").unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.message.as_str()),
            ("open_elsewhere", "This chat is open in a terminal")
        );
        let e = check_elsewhere(&open, "b").unwrap_err();
        assert_eq!(e.message, "This chat is open elsewhere");
        assert!(check_elsewhere(&open, "c").is_ok());
    }

    #[test]
    fn quit_is_asked_about_only_when_busy() {
        assert!(!must_ask(0, false));
        assert!(must_ask(1, false));
        assert!(!must_ask(1, true));
    }

    #[test]
    fn transcript_is_found_by_the_real_folder() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("real.dir");
        std::fs::create_dir(&real).unwrap();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let p = transcript_path(Path::new("/p"), &link, "id");
        assert_eq!(p, transcript_path(Path::new("/p"), &real, "id"));
        assert!(p.to_string_lossy().ends_with("-real-dir/id.jsonl"), "{p:?}");
    }

    /// The chats of the app over `state`; what they keep is in `dir`.
    pub(crate) fn manager(state: Arc<AppState>, dir: &Path) -> Arc<Manager> {
        Arc::new(Manager::new(Arc::new(host_of(state, dir))))
    }

    fn host(dir: &Path) -> AppHost {
        host_of(Arc::new(AppState::for_tests(dir.join("wt"))), dir)
    }

    fn host_of(state: Arc<AppState>, dir: &Path) -> AppHost {
        AppHost {
            state,
            modes: ModeStore::new(dir.join("modes.json")),
            models: ModelStore::new(dir.join("models.json")),
            rules: RuleStore::new(dir.join("rules.json")),
            agents: AgentChats::new(dir.join("agent-chats.json")),
            account: Arc::default(),
            app: Arc::default(),
        }
    }

    fn issue() -> Issue {
        serde_json::from_value(serde_json::json!({
            "key": "K-1", "summary": "s", "status": "Open"
        }))
        .unwrap()
    }

    fn architect() -> AgentChat {
        AgentChat {
            key: "K-1".into(),
            title: "Architect".into(),
            access: Access::Read,
            note: "Propose one solution.".into(),
            commands: Vec::new(),
            all_repos: false,
            mcp: vec![McpServer::Jira],
        }
    }

    #[test]
    fn a_research_may_ask_git_in_every_repository() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::for_tests(dir.path().join("wt")));
        let root = dir.path().join("repos");
        for repo in ["api", "web"] {
            std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
        }
        lock(&state.config).repo_root = Some(root.clone());
        let mut agent = architect();
        assert_eq!(git_repos_of(&state, &agent), [] as [PathBuf; 0]);
        agent.all_repos = true;
        let all = ["api", "web"].map(|r| root.join(r));
        assert_eq!(git_repos_of(&state, &agent), all);
    }

    #[test]
    fn launch_does_not_lock_the_config_twice() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let bin = PathBuf::from("/bin/claude");
            for agent in [None, Some(&architect())] {
                let l = host.launch_with(bin.clone(), "c1", agent, "{}", &issue(), Path::new("/x"));
                let _ = tx.send(l.unwrap().agent.is_some());
            }
        });
        for is_agents in [false, true] {
            let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(got, is_agents);
        }
    }

    #[test]
    fn an_agent_is_launched_with_its_note_repositories_and_servers() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let root = config::home_dir().join("root");
        {
            let mut config = lock(&host.state.config);
            config.repo_root = Some("~/root".into());
            config.analysis.jira_mcp_server = "my-jira".into();
        }
        let mut analysis = AnalysisState::new("K-1");
        analysis.repos = vec![
            serde_json::from_value(serde_json::json!({
                "name": "api", "branch": "main", "head": "h", "indexed": false
            }))
            .unwrap(),
        ];
        host.state.analysis.store().save(&analysis).unwrap();
        let worktree = dir.path().join("wt/K-1/web");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}/web/.git/worktrees/web", root.display()),
        )
        .unwrap();

        let claude_json = r#"{"mcpServers":{"my-jira":{"command":"uvx"}}}"#;
        let bin = PathBuf::from("/bin/claude");
        let cwd = dir.path().join("wt/K-1");
        let l = host
            .launch_with(bin, "c1", Some(&architect()), claude_json, &issue(), &cwd)
            .unwrap();
        assert!(l.context.note.starts_with("You are working on"));
        assert!(l.context.note.ends_with("\nPropose one solution."));
        let folder = format!("The task's folder is {}.", cwd.display());
        assert!(l.context.note.contains(&folder), "{}", l.context.note);
        let agent = l.agent.unwrap();
        assert!(agent.read_only);
        let args = agent.args.join(" ");
        let rule = format!("Bash(git -C {}/api log *)", root.display());
        assert!(args.contains(&rule), "{args}");
        let api = format!("- api: read only at {}/api\n", root.display());
        assert!(l.context.note.contains(&api), "{}", l.context.note);
        let rule = format!("Bash(git -C {} log *)", worktree.display());
        assert!(args.contains(&rule), "{args}");
        assert!(args.contains("mcp__my-jira__jira_get_issue"), "{args}");
    }

    #[test]
    fn an_agent_is_told_the_worktrees_of_its_own_run() {
        use crate::pipeline::commands::tests::{Quiet, is, until};
        use crate::pipeline::engine::{PipeState, Place};

        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        for repo in ["api", "web"] {
            let tree = dir.path().join("wt/K-1").join(repo);
            std::fs::create_dir_all(&tree).unwrap();
            let git = format!("gitdir: /root/{repo}/.git/worktrees/{repo}");
            std::fs::write(tree.join(".git"), git).unwrap();
        }
        let st = host.state.clone();
        st.pipelines.startup(Arc::new(Quiet));
        st.pipelines.prepare(&issue()).unwrap();
        until(&st, "the Architect", |run| {
            is(run, "solution", PipeState::Working)
        });
        let solution = "```jirmux-result\n{\"text\": \"One\", \"repos\": [{\"name\": \"api\"}], \"decisions\": []}\n```";
        host.turn_ended(TurnEnd::saying("solution", solution));
        until(&st, "the approval", |run| {
            is(run, "approval", PipeState::NeedsYou)
        });
        let api = dir.path().join("wt/K-1/api");
        let approved = Event::Approved {
            version: 1,
            places: vec![Place {
                repo: "api".into(),
                path: api.clone(),
                start: "abc".into(),
            }],
            picks: Vec::new(),
        };
        st.pipelines.ask("K-1", approved).unwrap();
        until(&st, "the code", |run| is(run, "code", PipeState::Working));

        let edits = AgentChat {
            access: Access::Edit,
            ..architect()
        };
        let note = |id: &str| {
            let bin = PathBuf::from("/bin/claude");
            let cwd = dir.path().join("wt/K-1");
            let l = host.launch_with(bin, id, Some(&edits), "{}", &issue(), &cwd);
            l.unwrap().context.note
        };
        let mine = note("code");
        assert!(
            mine.contains(&format!("- api: work in {}\n", api.display())),
            "{mine}"
        );
        assert!(mine.contains("- web: read only"), "{mine}");
        // Of a run that is gone, broken or not loaded yet.
        let old = note("another");
        assert!(
            old.contains("jirmux cannot tell now which worktrees") && !old.contains(": work in"),
            "{old}"
        );
        assert!(!old.contains("closed"), "{old}");
        st.pipelines.shutdown();
    }

    #[test]
    fn an_unreadable_record_of_an_agent_is_told() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("agent-chats.json"), "{").unwrap();
        let host = host(dir.path());
        let e = host.agent("c1").unwrap_err();
        assert!(e.message.contains("agent-chats.json"), "{e:?}");
        assert!(host.save_agent("c1", &architect()).is_err());
    }

    #[test]
    fn a_pipeline_hears_of_its_chats() {
        use crate::pipeline::commands::tests::{Quiet, is, until};
        use crate::pipeline::engine::{PipeState, Why};

        let dir = tempfile::tempdir().unwrap();
        // The deleted chats cannot be written down: a file is in the way.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let mut host = host(dir.path());
        let mut state = AppState::for_tests(dir.path().join("wt"));
        state.hidden_chats = JsonMap::new(blocked.join("hidden.json"));
        host.state = Arc::new(state);
        let st = host.state.clone();
        st.pipelines.startup(Arc::new(Quiet));
        st.pipelines.prepare(&issue()).unwrap();
        // Its chat is called `solution`.
        until(&st, "the Architect", |run| {
            is(run, "solution", PipeState::Working)
        });
        host.turn_started("solution", 1);
        until(&st, "a turn", |run| {
            run.steps["solution"].live.turn_since.is_some()
        });
        let mut end = TurnEnd::saying("solution", "Which of the two?");
        end.answers[0].read = vec![Quiet::MESSAGE.into()];
        host.turn_ended(end);
        until(&st, "a question", |run| {
            run.steps["solution"].why == Some(Why::Question)
        });

        let m = Manager::new(Arc::new(host));
        assert!(delete(&m, &st.pipelines, "solution".into()).is_err());
        // Answered after all that was told before.
        st.pipelines.ask("K-1", Event::Pause).unwrap();
        let run = st.pipelines.run("K-1").unwrap();
        assert_eq!(run.steps["solution"].why, Some(Why::Question));
        std::fs::remove_file(&blocked).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        delete(&m, &st.pipelines, "solution".into()).unwrap();
        until(&st, "the deletion", |run| {
            run.steps["solution"].why == Some(Why::ChatDeleted)
        });
        st.pipelines.shutdown();
    }

    #[test]
    fn an_agents_chat_is_found_after_a_restart_once_the_index_is_filled() {
        let dir = tempfile::tempdir().unwrap();
        let before = Manager::new(Arc::new(host(dir.path())));
        let chat = before.create_agent(architect(), ModelChoice::default());
        let id = chat.unwrap();
        let cwd = dir.path().join("wt/K-1");
        let projects = dir.path().join("projects");
        std::fs::create_dir_all(&cwd).unwrap();
        let record = serde_json::json!({
            "type": "user", "sessionId": id, "cwd": cwd,
            "timestamp": "2026-01-01T10:00:00.000Z", "message": {"content": "Propose"},
        });
        let transcript = transcript_path(&projects, &cwd, &id);
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, format!("{record}\n")).unwrap();

        let host = host(dir.path());
        let st = host.state.clone();
        let after = Manager::new(Arc::new(host));
        assert_eq!(after.snapshot(&id, 10).unwrap_err().code, "gone");
        lock(&st.index).refresh(&projects, &st.worktrees);
        let chat = after.snapshot(&id, 10).unwrap();
        assert!(chat.meta.read_only);
        assert_eq!(chat.items.len(), 1);
        assert!(after.has_transcript(&id));
    }
}
