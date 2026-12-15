use crate::config::{self, Config, lock};
use crate::jira::{Board, JiraClient};
use crate::launch;
use crate::sessions::{self, SessionIndex, SessionMeta, WorktreeRoot};
use crate::worktree::{self, Repo, WorktreePlan};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

pub struct AppState {
    pub config: Mutex<Config>,
    pub jira: tokio::sync::Mutex<Option<Arc<JiraClient>>>,
    pub watching: AtomicBool,
    pub index: Mutex<SessionIndex>,
    pub worktrees: WorktreeRoot,
}

impl AppState {
    pub fn load() -> Self {
        AppState {
            config: Mutex::new(config::load_config(&config::config_path())),
            jira: tokio::sync::Mutex::new(None),
            watching: AtomicBool::new(false),
            index: Mutex::new(SessionIndex::default()),
            worktrees: WorktreeRoot::new(config::worktrees_root()),
        }
    }
}

type Shared<'a> = State<'a, Arc<AppState>>;

/// Error returned by every command. `code` is stable and branched on by the
/// frontend: `not_configured`, `plan_changed` or `error`.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct CmdError {
    pub code: String,
    pub message: String,
}

impl CmdError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        CmdError {
            code: code.into(),
            message: message.into(),
        }
    }
    fn not_configured() -> Self {
        Self::new("not_configured", "Jira не настроена: укажите URL и токен")
    }
    fn plan_changed() -> Self {
        Self::new("plan_changed", "План изменился, подтвердите ещё раз")
    }
}

impl From<String> for CmdError {
    fn from(message: String) -> Self {
        CmdError::new("error", message)
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SessionSummary {
    pub count: u32,
    pub latest: Option<String>,
}

#[derive(Serialize)]
pub struct SettingsDto {
    pub jira_url: String,
    pub repo_roots: Vec<String>,
    pub has_token: bool,
}

#[derive(Serialize, Debug)]
pub struct RepoSessions {
    pub repo: String,
    pub path: String,
    pub sessions: Vec<SessionMeta>,
}

// ---- plain, Tauri-free logic ----

/// cwd of a session, taken from the index only; the folder must still exist.
fn resolve_resume(index: &SessionIndex, session_id: &str) -> Result<PathBuf, String> {
    let meta = index
        .find_session(session_id)
        .ok_or_else(|| "Сессия не найдена".to_string())?;
    if meta.cwd.is_dir() {
        Ok(meta.cwd.clone())
    } else {
        Err("Папка сессии удалена".to_string())
    }
}

fn task_sessions(index: &SessionIndex, key: &str, root: &WorktreeRoot) -> Vec<RepoSessions> {
    index
        .for_task(key, root)
        .into_iter()
        .map(|(repo, sessions)| RepoSessions {
            path: root
                .path
                .join(key)
                .join(&repo)
                .to_string_lossy()
                .into_owned(),
            repo,
            sessions,
        })
        .collect()
}

/// Session count and newest activity across all repos of each task.
fn session_summaries(
    index: &SessionIndex,
    keys: &[String],
    root: &WorktreeRoot,
) -> HashMap<String, SessionSummary> {
    keys.iter()
        .map(|key| {
            let all: Vec<SessionMeta> = task_sessions(index, key, root)
                .into_iter()
                .flat_map(|g| g.sessions)
                .collect();
            let latest = all.iter().filter_map(|s| s.last_activity.clone()).max();
            let summary = SessionSummary {
                count: all.len() as u32,
                latest,
            };
            (key.clone(), summary)
        })
        .collect()
}

fn settings_dto(cfg: &Config, has_token: bool) -> SettingsDto {
    SettingsDto {
        jira_url: cfg.jira_url.clone(),
        repo_roots: cfg
            .repo_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        has_token,
    }
}

fn repos_for(cfg: &Config) -> Vec<Repo> {
    let roots: Vec<PathBuf> = cfg
        .repo_roots
        .iter()
        .map(|r| config::expand_tilde(r))
        .collect();
    worktree::list_repos(&roots)
}

fn repo_from_path(repo_path: &str) -> Result<Repo, String> {
    let path = PathBuf::from(repo_path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "некорректный путь репозитория".to_string())?;
    Ok(Repo { name, path })
}

/// Folder name only: no separators, no `.`/`..`.
fn safe_component(s: &str) -> Result<(), String> {
    if s.is_empty() || s == "." || s == ".." || s.contains('/') || s.contains('\\') {
        return Err(format!("некорректное имя: {s}"));
    }
    Ok(())
}

fn existing_worktree(root: &Path, key: &str, repo: &str) -> Result<PathBuf, String> {
    safe_component(key)?;
    safe_component(repo)?;
    let dir = root.join(key).join(repo);
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("Worktree не найден: {}", dir.display()))
    }
}

fn jira_browse_url(jira_url: &str, key: &str) -> Result<String, CmdError> {
    safe_component(key)?;
    let base = jira_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(CmdError::not_configured());
    }
    Ok(format!("{base}/browse/{key}"))
}

async fn blocking<T, F>(f: F) -> Result<T, CmdError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CmdError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CmdError::from(format!("внутренняя ошибка: {e}")))?
}

/// Rescans session files; disk I/O happens outside the index lock.
/// Returns whether the index changed.
pub fn refresh_index(state: &AppState) -> bool {
    let stamps = lock(&state.index).stamps();
    let scan = sessions::scan(&sessions::projects_dir(), &state.worktrees, &stamps);
    lock(&state.index).apply(scan)
}

/// The shared Jira client, created on first use. The Keychain is read
/// without holding the client mutex.
async fn jira_client(state: &AppState) -> Result<Arc<JiraClient>, CmdError> {
    if let Some(c) = state.jira.lock().await.clone() {
        return Ok(c);
    }
    let url = lock(&state.config).jira_url.trim().to_string();
    if url.is_empty() {
        return Err(CmdError::not_configured());
    }
    let token = blocking(|| Ok(config::get_token()))
        .await?
        .filter(|t| !t.is_empty())
        .ok_or_else(CmdError::not_configured)?;
    let mut guard = state.jira.lock().await;
    Ok(guard
        .get_or_insert_with(|| Arc::new(JiraClient::new(url, token)))
        .clone())
}

// ---- Tauri commands ----

#[tauri::command]
pub async fn get_settings(state: Shared<'_>) -> Result<SettingsDto, CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        Ok(settings_dto(
            &lock(&st.config),
            config::get_token().is_some(),
        ))
    })
    .await
}

#[tauri::command]
pub async fn save_settings(
    state: Shared<'_>,
    jira_url: String,
    repo_roots: Vec<String>,
    token: Option<String>,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let cfg = Config {
            jira_url: jira_url.trim().to_string(),
            repo_roots: repo_roots.into_iter().map(PathBuf::from).collect(),
        };
        config::save_config(&config::config_path(), &cfg).map_err(|e| e.to_string())?;
        if let Some(t) = token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            config::set_token(t)?;
        }
        *lock(&st.config) = cfg;
        Ok(())
    })
    .await?;
    *state.jira.lock().await = None;
    Ok(())
}

#[tauri::command]
pub async fn get_board(state: Shared<'_>) -> Result<Board, CmdError> {
    let client = jira_client(&state).await?;
    Ok(client.fetch_board().await.map_err(|e| e.to_string())?)
}

#[tauri::command]
pub async fn get_task_sessions(
    state: Shared<'_>,
    key: String,
) -> Result<Vec<RepoSessions>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(task_sessions(&lock(&st.index), &key, &st.worktrees))).await
}

#[tauri::command]
pub async fn get_session_summaries(
    state: Shared<'_>,
    keys: Vec<String>,
) -> Result<HashMap<String, SessionSummary>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(session_summaries(&lock(&st.index), &keys, &st.worktrees))).await
}

/// Explicit rescan (called when a task panel opens).
#[tauri::command]
pub async fn refresh_sessions(state: Shared<'_>) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        refresh_index(&st);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn list_repos(state: Shared<'_>) -> Result<Vec<Repo>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(repos_for(&lock(&st.config)))).await
}

#[tauri::command]
pub async fn plan_worktree(key: String, repo_path: String) -> Result<WorktreePlan, CmdError> {
    blocking(move || {
        safe_component(&key)?;
        Ok(worktree::plan(
            &repo_from_path(&repo_path)?,
            &key,
            &config::worktrees_root(),
        )?)
    })
    .await
}

#[tauri::command]
pub async fn create_worktree_and_start(
    key: String,
    summary: String,
    repo_path: String,
    base: Option<String>,
    expected_plan: WorktreePlan,
) -> Result<String, CmdError> {
    blocking(move || {
        safe_component(&key)?;
        let repo = repo_from_path(&repo_path)?;
        let plan = worktree::plan(&repo, &key, &config::worktrees_root())?;
        if plan != expected_plan {
            return Err(CmdError::plan_changed());
        }
        let path = worktree::create(&repo, &plan, base.as_deref())?;
        let id = uuid::Uuid::new_v4().to_string();
        launch::launch(&launch::new_command(
            &path,
            &id,
            &launch::session_name(&key, &summary),
        ))?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
pub async fn start_session(key: String, summary: String, repo: String) -> Result<(), CmdError> {
    blocking(move || {
        let dir = existing_worktree(&config::worktrees_root(), &key, &repo)?;
        let id = uuid::Uuid::new_v4().to_string();
        Ok(launch::launch(&launch::new_command(
            &dir,
            &id,
            &launch::session_name(&key, &summary),
        ))?)
    })
    .await
}

#[tauri::command]
pub async fn resume_session(state: Shared<'_>, session_id: String) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        refresh_index(&st);
        let cwd = resolve_resume(&lock(&st.index), &session_id)?;
        Ok(launch::launch(&launch::resume_command(&cwd, &session_id))?)
    })
    .await
}

#[tauri::command]
pub async fn open_in_jira(app: AppHandle, state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let url = jira_browse_url(&lock(&state.config).jira_url, &key)?;
    Ok(app
        .opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())?)
}

// ---- background indexing ----

/// Watches `~/.claude/projects`; after a 500 ms quiet period refreshes the
/// index and emits `sessions-changed`. Silently skipped if the dir is absent.
pub fn start_watcher(app: AppHandle, state: Arc<AppState>) {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = sessions::projects_dir();
    if !dir.is_dir() || state.watching.swap(true, Ordering::SeqCst) {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let started = notify::recommended_watcher(tx).ok().and_then(|mut w| {
        w.watch(&dir, RecursiveMode::Recursive).ok()?;
        Some(w)
    });
    let Some(watcher) = started else {
        state.watching.store(false, Ordering::SeqCst);
        return;
    };
    std::thread::spawn(move || {
        let _watcher = watcher; // keep alive for the thread's lifetime
        while rx.recv().is_ok() {
            while rx.recv_timeout(Duration::from_millis(500)).is_ok() {}
            if refresh_index(&state) {
                let _ = app.emit("sessions-changed", ());
            }
        }
    });
}

/// Window focus: rescan sessions, notify the UI, and start the watcher if it
/// could not start earlier (e.g. `~/.claude/projects` did not exist yet).
pub fn on_focus(app: AppHandle, state: Arc<AppState>) {
    std::thread::spawn(move || {
        let changed = refresh_index(&state);
        if !state.watching.load(Ordering::SeqCst) {
            start_watcher(app.clone(), state);
        }
        if changed {
            let _ = app.emit("sessions-changed", ());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn plan_equality_detects_any_change() {
        let reuse = WorktreePlan::Reuse {
            path: PathBuf::from("/x"),
        };
        assert_eq!(reuse, reuse.clone());
        let other_path = WorktreePlan::Reuse {
            path: PathBuf::from("/y"),
        };
        assert_ne!(reuse, other_path);
        let conflict = WorktreePlan::Conflict { reason: "r".into() };
        assert_ne!(reuse, conflict);
        let plan: WorktreePlan =
            serde_json::from_str(&serde_json::to_string(&reuse).unwrap()).unwrap();
        assert_eq!(plan, reuse);
    }

    #[test]
    fn errors_carry_stable_codes() {
        assert_eq!(CmdError::from("boom".to_string()).code, "error");
        assert_eq!(CmdError::plan_changed().code, "plan_changed");
        assert_eq!(
            jira_browse_url(" ", "K-1").unwrap_err().code,
            "not_configured"
        );
    }

    #[test]
    fn resume_uses_indexed_cwd() {
        let t = tempfile::tempdir().unwrap();
        let wt = t.path().join("worktrees/K-1/r");
        fs::create_dir_all(&wt).unwrap();
        let proj = t
            .path()
            .join("projects")
            .join(sessions::encode_project_name(&wt));
        fs::create_dir_all(&proj).unwrap();
        let line = format!(
            r#"{{"type":"user","sessionId":"id","cwd":"{}","timestamp":"2026-01-01T10:00:00.000Z","message":{{"content":"hi"}}}}"#,
            wt.display()
        );
        fs::write(proj.join("id.jsonl"), line + "\n").unwrap();
        let mut idx = SessionIndex::default();
        idx.refresh(
            &t.path().join("projects"),
            &WorktreeRoot::new(t.path().join("worktrees")),
        );
        assert_eq!(resolve_resume(&idx, "id").unwrap(), wt);
        assert!(resolve_resume(&idx, "nope").is_err());
        fs::remove_dir_all(&wt).unwrap();
        assert_eq!(
            resolve_resume(&idx, "id").unwrap_err(),
            "Папка сессии удалена"
        );
    }
}
