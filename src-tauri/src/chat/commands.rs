//! Tauri commands of the chats, and what the chats need from the app.

use super::agents::{self, Elsewhere};
use super::context::{self, ContextInput, TaskRepo};
use super::manager::{
    Answer, ChatError, ChatSnapshot, ChatState, ChatSummary, ChatUpdate, Host, Known, Launch,
    LiveTask, Manager,
};
use crate::analysis;
use crate::commands::{
    AppState, CmdError, Shared, blocking, checked_plan, refresh_index, repo_from_path,
    safe_component,
};
use crate::config::{self, lock};
use crate::jira::Issue;
use crate::worktree::{self, WorktreePlan};
use crate::{launch, sessions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// How long an interrupted turn may take to end when the app quits.
const QUIT_GRACE: Duration = Duration::from_secs(2);

/// The chats, managed by Tauri. Made before the app is, hence the late handle.
pub struct Chats {
    pub manager: Arc<Manager>,
    app: Arc<OnceLock<AppHandle>>,
    quitting: AtomicBool,
}

type SharedChats<'a> = State<'a, Arc<Chats>>;

struct AppHost {
    state: Arc<AppState>,
    app: Arc<OnceLock<AppHandle>>,
}

/// Where Claude Code keeps the transcript of a chat run in `cwd`.
fn transcript_path(projects: &Path, cwd: &Path, id: &str) -> PathBuf {
    let cwd = crate::worktree::canon(cwd);
    projects
        .join(sessions::encode_project_name(&cwd))
        .join(format!("{id}.jsonl"))
}

/// The note and the memory setting of a chat, for jirmux and for Rex alike.
fn context_of(st: &AppState, issue: &Issue, cwd: &Path) -> (String, Option<String>) {
    let repo_root = lock(&st.config).repo_root.clone();
    let task_dir = config::worktrees_root().join(&issue.key);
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
        repos: &context::task_repos(&task_dir),
        projects_dir: &projects,
    });
    let user = std::fs::read_to_string(config::home_dir().join(".claude/settings.json"))
        .unwrap_or_default();
    let settings = context::memory_settings(cwd, &task_dir, repo_root.as_deref(), &projects, &user);
    (note, settings)
}

impl Host for AppHost {
    fn known(&self, id: &str) -> Option<Known> {
        let index = lock(&self.state.index);
        let meta = index.find_session(id)?;
        Some(Known {
            key: self.state.worktrees.task_key(&meta.cwd)?,
            cwd: meta.cwd.clone(),
            mode: meta.mode.clone(),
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

    fn launch(&self, issue: &Issue, cwd: &Path) -> Result<Launch, ChatError> {
        let bin = launch::find_claude().ok_or_else(|| {
            ChatError::new(
                "not_found",
                "claude not found in PATH, ~/.local/bin, ~/.claude/local or ~/.nvm",
            )
        })?;
        let (note, settings) = context_of(&self.state, issue, cwd);
        Ok(Launch {
            bin,
            env: lock(&self.state.config).agent_env.clone(),
            note,
            settings,
        })
    }

    fn emit(&self, update: &ChatUpdate) {
        if let Some(app) = self.app.get() {
            let _ = app.emit("chat-update", update);
        }
    }
}

/// Whether quitting has to be confirmed first.
fn must_ask(busy: usize, confirmed: bool) -> bool {
    busy > 0 && !confirmed
}

impl Chats {
    pub fn new(state: Arc<AppState>) -> Self {
        let app = Arc::new(OnceLock::new());
        let host = AppHost {
            state,
            app: app.clone(),
        };
        Chats {
            manager: Arc::new(Manager::new(Arc::new(host))),
            app,
            quitting: AtomicBool::new(false),
        }
    }

    pub fn set_app(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    /// True when the app may quit now; otherwise the UI is told to ask.
    pub fn may_quit(&self) -> bool {
        let busy = self.manager.busy();
        if !must_ask(busy, self.quitting.load(Ordering::SeqCst)) {
            return true;
        }
        if let Some(app) = self.app.get() {
            let _ = app.emit("quit-requested", busy);
        }
        false
    }

    pub fn shutdown(&self) {
        self.manager.shutdown(QUIT_GRACE);
    }
}

/// Refuses a chat that is open in another process, unless the user agreed.
fn check_elsewhere(
    open: &HashMap<String, Elsewhere>,
    id: &str,
    anyway: bool,
) -> Result<(), CmdError> {
    match open.get(id) {
        Some(place) if !anyway => {
            let place = match place {
                Elsewhere::Rex => "in Rex",
                Elsewhere::Other => "elsewhere",
            };
            Err(CmdError::new(
                "open_elsewhere",
                format!("This chat is open {place}"),
            ))
        }
        _ => Ok(()),
    }
}

fn elsewhere(m: &Manager) -> HashMap<String, Elsewhere> {
    launch::find_claude()
        .map(|bin| agents::others(&bin, &m.pids()))
        .unwrap_or_default()
}

#[tauri::command]
pub async fn list_chats(
    state: Shared<'_>,
    chats: SharedChats<'_>,
    key: String,
) -> Result<Vec<ChatSummary>, CmdError> {
    let (st, m) = (state.inner().clone(), chats.manager.clone());
    blocking(move || {
        let metas = lock(&st.index).chats(&key, &st.worktrees);
        let indexed = metas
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

#[tauri::command]
pub async fn list_task_repos(key: String) -> Result<Vec<TaskRepo>, CmdError> {
    blocking(move || {
        safe_component(&key)?;
        Ok(context::task_repos(&config::worktrees_root().join(&key)))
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
        if !anyway && !m.is_running(&id) {
            check_elsewhere(&elsewhere(&m), &id, false)?;
        }
        Ok(m.send(&id, &issue, &text)?)
    })
    .await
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

#[tauri::command]
pub async fn stop_chat(chats: SharedChats<'_>, id: String) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.stop(&id)?)).await
}

#[tauri::command]
pub async fn retry_chat(chats: SharedChats<'_>, id: String) -> Result<(), CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.retry(&id)?)).await
}

#[tauri::command]
pub async fn chat_action_output(
    chats: SharedChats<'_>,
    id: String,
    action_id: String,
) -> Result<Option<String>, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.output(&id, &action_id)?)).await
}

/// Moves a chat to a Rex window. `anyway`: the user agreed to stop it here,
/// or to have it open twice.
#[tauri::command]
pub async fn open_chat_in_rex(
    app: AppHandle,
    state: Shared<'_>,
    chats: SharedChats<'_>,
    id: String,
    issue: Issue,
    anyway: bool,
) -> Result<(), CmdError> {
    let (st, m) = (state.inner().clone(), chats.manager.clone());
    blocking(move || {
        refresh_index(&app, &st);
        if m.is_running(&id) && !anyway {
            return Err(CmdError::new("running", "This chat is running in jirmux"));
        }
        check_elsewhere(&elsewhere(&m), &id, anyway)?;
        let chat = m.release(&id)?;
        if !chat.cwd.is_dir() {
            return Err(CmdError::new(
                "folder",
                "The chat's folder has been deleted",
            ));
        }
        let (note, settings) = context_of(&st, &issue, &chat.cwd);
        let mut extra = vec![
            "--system-prompt-snapshot".to_string(),
            "off".into(),
            "--append-system-prompt".into(),
            note,
        ];
        if let Some(s) = settings {
            extra.extend(["--settings".into(), s]);
        }
        let env = lock(&st.config).agent_env.clone();
        let cmd = launch::resume_command(&chat.cwd, &id, &env, &extra);
        Ok(launch::launch(&chat.key, &cmd)?)
    })
    .await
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
pub async fn live_chat_tasks(chats: SharedChats<'_>) -> Result<Vec<LiveTask>, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.live_tasks())).await
}

/// How many chats a quit would interrupt.
#[tauri::command]
pub async fn busy_chats(chats: SharedChats<'_>) -> Result<usize, CmdError> {
    let m = chats.manager.clone();
    blocking(move || Ok(m.busy())).await
}

/// Quits after the user agreed to interrupt the running chats.
#[tauri::command]
pub fn quit(app: AppHandle, chats: SharedChats<'_>) {
    chats.quitting.store(true, Ordering::SeqCst);
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_elsewhere_needs_consent() {
        let open = HashMap::from([
            ("a".to_string(), Elsewhere::Rex),
            ("b".to_string(), Elsewhere::Other),
        ]);
        let e = check_elsewhere(&open, "a", false).unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.message.as_str()),
            ("open_elsewhere", "This chat is open in Rex")
        );
        let e = check_elsewhere(&open, "b", false).unwrap_err();
        assert_eq!(e.message, "This chat is open elsewhere");
        assert!(check_elsewhere(&open, "a", true).is_ok());
        assert!(check_elsewhere(&open, "c", false).is_ok());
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
}
