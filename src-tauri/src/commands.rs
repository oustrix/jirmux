use crate::analysis::agent::{self, Cancel, Event, RunResult};
use crate::analysis::runner::{
    AnalysisSummary, AnalysisView, BoardTask, ClaudeCall, Deps, Env, Runner,
};
use crate::analysis::store::{AnalysisState, Store};
use crate::bitbucket::{Bitbucket, BitbucketError, NewPr, Site};
use crate::chat::manager::ChatError;
use crate::chat::store::JsonMap;
use crate::code_index::{self, CodeIndexStatus, IndexedProject};
use crate::config::{self, Config, PipelineConfig, lock};
use crate::jira::{
    Board, Issue, IssueDetails, JiraClient, JiraError, PlanIssue, Sprint, TaskContext,
};
use crate::pipeline::runner::Pipelines;
use crate::pipeline::store::RunStore;
use crate::pulls::{self, RepoPulls, draft::Draft};
use crate::review::{self, Changes, FileDiff, FileId, Scope};
use crate::sessions::{self, SessionIndex, SessionMeta, WorktreeRoot};
use crate::worktree::{self, Repo, TaskRepo, WorktreePlan};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;
use ts_rs::TS;

/// Requests to Bitbucket at once.
const BITBUCKET_REQUESTS: usize = 6;

pub struct AppState {
    pub config: Mutex<Config>,
    pub jira: tokio::sync::Mutex<Option<Arc<JiraClient>>>,
    /// Held for a whole connect or disconnect, of Jira and of Bitbucket (token read, check, Keychain and config
    /// writes, client cache), so two connects never interleave their writes.
    pub connect: tokio::sync::Mutex<()>,
    pub watching: AtomicBool,
    /// Held while `code_index_repos` runs: one indexing pass at a time.
    pub indexing: Mutex<()>,
    pub index: Mutex<SessionIndex>,
    /// Held across a whole scan + apply so refreshes never interleave and an
    /// older scan can never be applied over a newer one. The index lock itself
    /// is released during the disk I/O.
    pub refresh: Mutex<()>,
    pub worktrees: WorktreeRoot,
    pub analysis: Arc<Runner>,
    pub pipelines: Arc<Pipelines>,
    /// The issues of the last board.
    pub board: Mutex<Vec<Issue>>,
    /// Chats the user deleted: jirmux no longer shows them, Claude Code
    /// keeps their transcripts. Only read through `chats_of` and `find_chat`.
    pub hidden_chats: JsonMap<()>,
    /// Board-poll Jira lookups for the analysis that failed lately.
    failed_lookups: FailedLookups,
    /// The connection to Bitbucket, once used. `connect` is held for a change
    /// of it, so that a slow server does not hold up those who only read it.
    bitbucket: tokio::sync::Mutex<Option<Arc<Bitbucket>>>,
}

impl AppState {
    pub fn load() -> Self {
        AppState {
            config: Mutex::new(config::load_config(&config::config_path())),
            jira: tokio::sync::Mutex::new(None),
            connect: tokio::sync::Mutex::new(()),
            watching: AtomicBool::new(false),
            indexing: Mutex::new(()),
            index: Mutex::new(SessionIndex::default()),
            refresh: Mutex::new(()),
            worktrees: WorktreeRoot::new(config::worktrees_root()),
            analysis: Arc::new(Runner::new(
                Store::new(config::analysis_root()),
                config::worktrees_root(),
            )),
            pipelines: Pipelines::new(RunStore::new(config::home_dir().join(".jirmux/pipeline"))),
            board: Mutex::default(),
            hidden_chats: JsonMap::new(config::home_dir().join(".jirmux/hidden-chats.json")),
            failed_lookups: FailedLookups::default(),
            bitbucket: tokio::sync::Mutex::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_tests(worktrees: PathBuf) -> Self {
        AppState {
            config: Mutex::new(Config::default()),
            jira: tokio::sync::Mutex::new(None),
            connect: tokio::sync::Mutex::new(()),
            watching: AtomicBool::new(false),
            indexing: Mutex::new(()),
            index: Mutex::new(SessionIndex::default()),
            refresh: Mutex::new(()),
            analysis: Arc::new(Runner::new(
                Store::new(
                    std::env::temp_dir()
                        .join(format!("jirmux-test-analysis-{}", uuid::Uuid::new_v4())),
                ),
                worktrees.clone(),
            )),
            pipelines: Pipelines::new(RunStore::new(
                std::env::temp_dir().join(format!("jirmux-test-pipeline-{}", uuid::Uuid::new_v4())),
            )),
            board: Mutex::default(),
            worktrees: WorktreeRoot::new(worktrees),
            hidden_chats: JsonMap::new(
                std::env::temp_dir()
                    .join(format!("jirmux-test-hidden-{}.json", uuid::Uuid::new_v4())),
            ),
            failed_lookups: FailedLookups::default(),
            bitbucket: tokio::sync::Mutex::default(),
        }
    }

    /// The task's chats the user did not delete, newest first.
    pub fn chats_of(&self, key: &str) -> Vec<SessionMeta> {
        let mut all = lock(&self.index).chats(key, &self.worktrees);
        self.hidden_chats.retain_absent(&mut all, |m| &m.id);
        all
    }

    /// A chat the user did not delete.
    pub fn find_chat(&self, id: &str) -> Option<SessionMeta> {
        if self.hidden_chats.contains(id) {
            return None;
        }
        lock(&self.index).find_session(id).cloned()
    }
}

pub(crate) type Shared<'a> = State<'a, Arc<AppState>>;

/// Error returned by every command. `code` is stable and branched on by the
/// frontend: `not_configured`, `plan_changed`, `auth`, `tls`, `reserved_var`,
/// `open_elsewhere`, `branch_moved`, `git_failed`, `agent_changed`, the codes of
/// `ChatError`, or `error`. `message` is for display; `detail` carries machine-readable data for
/// codes that need it (`reserved_var`: the variable name,
/// `git_failed`: what git said).
#[derive(Serialize, Debug, Clone, PartialEq, TS)]
#[ts(export, rename = "ApiError")]
pub struct CmdError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

impl CmdError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        CmdError {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }
    pub(crate) fn with_detail(self, detail: String) -> Self {
        CmdError {
            detail: Some(detail),
            ..self
        }
    }
    fn reserved_var(name: &str) -> Self {
        CmdError {
            detail: Some(name.into()),
            ..Self::new("reserved_var", format!("Reserved shell variable: {name}"))
        }
    }
    fn not_configured() -> Self {
        Self::new(
            "not_configured",
            "Jira is not configured: enter the URL and token",
        )
    }
    /// An agent's file is not what the user's changes were made to.
    pub(crate) fn agent_changed() -> Self {
        Self::new(
            "agent_changed",
            "The agent's file has changed meanwhile: not saved",
        )
    }
    pub(crate) fn plan_changed() -> Self {
        Self::new("plan_changed", "The plan has changed, please confirm again")
    }
}

impl From<String> for CmdError {
    fn from(message: String) -> Self {
        CmdError::new("error", message)
    }
}

impl From<ChatError> for CmdError {
    fn from(e: ChatError) -> Self {
        CmdError::new(&e.code, e.message)
    }
}

impl From<JiraError> for CmdError {
    fn from(e: JiraError) -> Self {
        let code = match e {
            JiraError::Unauthorized => "auth",
            JiraError::Tls(_) => "tls",
            JiraError::Http(_) | JiraError::Network(_) | JiraError::Parse(_) => "error",
        };
        CmdError::new(code, e.to_string())
    }
}

impl From<BitbucketError> for CmdError {
    fn from(e: BitbucketError) -> Self {
        let code = match e {
            BitbucketError::Unauthorized(_) => "auth",
            BitbucketError::Tls(_) => "tls",
            _ => "error",
        };
        CmdError::new(code, e.to_string())
    }
}

#[derive(Serialize, Debug, PartialEq, TS)]
#[ts(export)]
pub struct SessionSummary {
    pub count: u32,
    pub latest: Option<String>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "Settings")]
pub struct SettingsDto {
    pub jira_url: String,
    pub repo_root: Option<String>,
    pub has_token: bool,
    pub jira_insecure_tls: bool,
    /// Empty: not connected.
    pub bitbucket_url: String,
    pub bitbucket_insecure_tls: bool,
    pub agent_env: Vec<EnvVar>,
    pub status_order: Vec<String>,
    /// What "Reset to default" in Settings puts back.
    pub default_status_order: Vec<String>,
    pub pipeline: PipelineConfig,
}

/// Sent as `code-index-progress` after each repository `code_index_repos`
/// indexed (or failed to).
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct CodeIndexProgress {
    pub repo: String,
    pub done: u32,
    pub total: u32,
    pub error: Option<String>,
}

// ---- plain, Tauri-free logic ----

/// Chat count and newest activity of each task.
fn session_summaries(st: &AppState, keys: &[String]) -> HashMap<String, SessionSummary> {
    keys.iter()
        .map(|key| {
            let all = st.chats_of(key);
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
        repo_root: cfg
            .repo_root
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        has_token,
        jira_insecure_tls: cfg.jira_insecure_tls,
        bitbucket_url: cfg.bitbucket_url.clone(),
        bitbucket_insecure_tls: cfg.bitbucket_insecure_tls,
        agent_env: cfg
            .agent_env
            .iter()
            .map(|(name, value)| EnvVar {
                name: name.clone(),
                value: value.clone(),
            })
            .collect(),
        status_order: cfg.status_order.clone(),
        default_status_order: config::default_status_order(),
        pipeline: cfg.pipeline.clone(),
    }
}

/// Settings rows to the stored order: trimmed, empty rows dropped.
fn clean_status_order(rows: Vec<String>) -> Vec<String> {
    rows.into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect()
}

/// Adds a day off (`YYYY-MM-DD`, `to` inclusive); one with the same range
/// is replaced, the list stays sorted by `from`.
fn add_day_off_to(
    days: &mut Vec<config::DayOff>,
    from: &str,
    to: &str,
    label: &str,
) -> Result<(), CmdError> {
    let day = config::DayOff::new(from, to, label).map_err(CmdError::from)?;
    remove_day_off_from(days, &day.from, &day.to);
    days.push(day);
    config::sort_days_off(days);
    Ok(())
}

fn remove_day_off_from(days: &mut Vec<config::DayOff>, from: &str, to: &str) {
    days.retain(|d| !(d.from == from && d.to == to));
}

/// Settings rows to a validated map: names are trimmed (values are not),
/// rows with an empty name are dropped, duplicates and bad names are errors.
fn env_map(vars: Vec<EnvVar>) -> Result<BTreeMap<String, String>, CmdError> {
    let mut map = BTreeMap::new();
    for v in vars {
        let name = v.name.trim();
        if name.is_empty() {
            continue;
        }
        if config::zsh_reserved(name) {
            return Err(CmdError::reserved_var(name));
        }
        if !config::valid_env_name(name) {
            return Err(format!("Invalid environment variable name: {name}").into());
        }
        if map.insert(name.to_string(), v.value).is_some() {
            return Err(format!("Duplicate environment variable: {name}").into());
        }
    }
    Ok(map)
}

pub(crate) fn repos_for(cfg: &Config) -> Vec<Repo> {
    cfg.root()
        .map(|root| worktree::list_repos(&root))
        .unwrap_or_default()
}

/// Indexes, one by one, the repositories of the root named in `names`;
/// unknown names are skipped, a failure does not stop the rest.
fn index_repos(
    bin: &Path,
    repos: &[Repo],
    names: &[String],
    mut emit: impl FnMut(CodeIndexProgress),
) {
    let todo: Vec<&Repo> = repos.iter().filter(|r| names.contains(&r.name)).collect();
    let total = todo.len() as u32;
    for (i, repo) in todo.into_iter().enumerate() {
        emit(CodeIndexProgress {
            repo: repo.name.clone(),
            done: i as u32 + 1,
            total,
            error: code_index::index_repo(bin, &repo.path).err(),
        });
    }
}

/// The guard of the running indexing pass, or the error a second one gets.
fn claim_indexing(lock: &Mutex<()>) -> Result<std::sync::MutexGuard<'_, ()>, CmdError> {
    config::try_lock(lock).ok_or_else(|| "Indexing is already running".to_string().into())
}

fn indexing_now(lock: &Mutex<()>) -> bool {
    config::try_lock(lock).is_none()
}

pub(crate) fn repo_from_path(repo_path: &str) -> Result<Repo, String> {
    let path = PathBuf::from(repo_path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "invalid repository path".to_string())?;
    Ok(Repo { name, path })
}

/// Folder name only: no separators, no `.`/`..`.
pub(crate) fn safe_component(s: &str) -> Result<(), String> {
    if s.is_empty() || s == "." || s == ".." || s.contains('/') || s.contains('\\') {
        return Err(format!("invalid name: {s}"));
    }
    Ok(())
}

fn jira_browse_url(jira_url: &str, key: &str) -> Result<String, CmdError> {
    safe_component(key)?;
    let base = jira_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(CmdError::not_configured());
    }
    Ok(format!("{base}/browse/{key}"))
}

/// Links from issue descriptions open in the browser only for these schemes.
fn open_url_scheme_allowed(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| u.starts_with(p))
}

pub(crate) async fn blocking<T, F>(f: F) -> Result<T, CmdError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CmdError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CmdError::from(format!("internal error: {e}")))?
}

/// Rescans session files and calls `notify` when the index changed.
/// Refreshes are serialized by `state.refresh`; disk I/O happens outside the
/// index lock. Returns whether the index changed.
fn refresh_with(
    state: &AppState,
    scan: impl FnOnce(&HashMap<PathBuf, sessions::Stamp>) -> sessions::Scan,
    notify: impl FnOnce(),
) -> bool {
    let _serial = lock(&state.refresh);
    let stamps = lock(&state.index).stamps();
    let scan = scan(&stamps);
    let changed = lock(&state.index).apply(scan);
    if changed {
        notify();
    }
    changed
}

/// The only production entry point for refreshing the index: every caller
/// gets `sessions-changed` emitted when its refresh changed anything.
pub fn refresh_index(app: &AppHandle, state: &AppState) -> bool {
    refresh_with(
        state,
        |stamps| sessions::scan(&sessions::projects_dir(), &state.worktrees, stamps),
        || {
            let _ = app.emit("sessions-changed", ());
        },
    )
}

/// Re-plans and refuses (`plan_changed`) unless the result is exactly the
/// plan the user confirmed.
pub(crate) fn checked_plan(
    repo: &Repo,
    key: &str,
    worktrees_root: &Path,
    expected: &WorktreePlan,
) -> Result<WorktreePlan, CmdError> {
    safe_component(key)?;
    let plan = worktree::plan(repo, key, worktrees_root)?;
    if &plan != expected {
        return Err(CmdError::plan_changed());
    }
    Ok(plan)
}

/// Validates the connection before persisting anything: the Jira check runs
/// first, then `save_connection`. Without a new token the saved one is checked
/// and kept, see `token_for`. Only the Jira fields are applied, to the config as
/// it is when the check finishes, so changes saved meanwhile by other sections
/// survive. The whole run holds `st.connect`, so concurrent connects apply one
/// after another and never pair one call's URL with another's token. On success
/// the checked client becomes the shared one.
#[allow(clippy::too_many_arguments)]
async fn apply_jira<F, Fut>(
    st: &Arc<AppState>,
    config_path: PathBuf,
    url: &str,
    token: Option<&str>,
    insecure: bool,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
    check: F,
    set_token: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
) -> Result<(), CmdError>
where
    F: FnOnce(Arc<JiraClient>) -> Fut,
    Fut: std::future::Future<Output = Result<(), JiraError>>,
{
    let _connect = st.connect.lock().await;
    let before = lock(&st.config).jira_url.clone();
    let result = check_and_save(
        st,
        config_path,
        url,
        token,
        insecure,
        saved_token,
        check,
        set_token,
    )
    .await;
    match result {
        Ok(client) => *st.jira.lock().await = Some(client),
        Err(e) => {
            // The old connection goes on, unless its address was lost.
            if lock(&st.config).jira_url != before {
                *st.jira.lock().await = None;
            }
            return Err(e);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn check_and_save<F, Fut>(
    st: &Arc<AppState>,
    config_path: PathBuf,
    url: &str,
    token: Option<&str>,
    insecure: bool,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
    check: F,
    set_token: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
) -> Result<Arc<JiraClient>, CmdError>
where
    F: FnOnce(Arc<JiraClient>) -> Fut,
    Fut: std::future::Future<Output = Result<(), JiraError>>,
{
    let url = server_url("Jira", url)?;
    let new_token = token.and_then(typed_token);
    let saved_url = lock(&st.config).jira_url.clone();
    let effective = token_for(&url, &saved_url, new_token.clone(), saved_token)
        .await?
        .ok_or_else(CmdError::not_configured)?;
    let client = Arc::new(JiraClient::new(url.clone(), effective, insecure));
    check(client.clone()).await?;
    let put = move |c: &mut Config, url: &str| {
        c.jira_url = url.to_string();
        c.jira_insecure_tls = insecure;
    };
    let restore = |c: &mut Config, old: &Config| {
        c.jira_url = old.jira_url.clone();
        c.jira_insecure_tls = old.jira_insecure_tls;
    };
    let moved = url != saved_url;
    save_connection(
        st,
        config_path,
        url,
        moved,
        new_token,
        set_token,
        put,
        restore,
    )
    .await?;
    Ok(client)
}

/// The token to check `url` with; `None` when there is none. The saved one goes
/// to no other address than it was entered for: for that a new one is asked, with
/// the code `auth`, which makes the settings show the field.
async fn token_for(
    url: &str,
    saved_url: &str,
    new: Option<String>,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
) -> Result<Option<String>, CmdError> {
    if new.is_some() {
        return Ok(new);
    }
    if url != saved_url {
        return Err(CmdError::new("auth", "Enter a token for this server"));
    }
    blocking(move || Ok(saved_token())).await
}

/// Saves a checked connection: the token, then what `put` changes. Whatever
/// fails halfway, a new token is never left with the address of another server.
/// `moved`: the address is not the saved one. `restore` takes back what `put`
/// changed.
#[allow(clippy::too_many_arguments)]
async fn save_connection(
    st: &Arc<AppState>,
    config_path: PathBuf,
    url: String,
    moved: bool,
    new_token: Option<String>,
    set_token: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
    put: impl Fn(&mut Config, &str) + Send + 'static,
    restore: impl Fn(&mut Config, &Config) + Send + 'static,
) -> Result<(), CmdError> {
    let st = st.clone();
    blocking(move || {
        let save = |change: &dyn Fn(&mut Config)| {
            let mut cfg = lock(&st.config);
            *cfg = update_config(&config_path, &cfg, |c| {
                change(c);
                Ok(())
            })?;
            Ok::<_, CmdError>(())
        };
        if let Some(t) = new_token {
            let before = lock(&st.config).clone();
            if moved {
                // In memory too: another section may save meanwhile, and nobody
                // may take the old address with the new token.
                save(&|c| put(c, ""))?;
            }
            // Not under the config's lock: macOS may ask the user first.
            if let Err(e) = set_token(&t) {
                save(&|c| restore(c, &before))?;
                return Err(e.into());
            }
        }
        save(&|c| put(c, &url))
    })
    .await
}

/// The address of `server` as it is saved.
fn server_url(server: &str, typed: &str) -> Result<String, CmdError> {
    let url = typed.trim().trim_end_matches('/');
    if url.starts_with("http://") || url.starts_with("https://") {
        return Ok(url.to_string());
    }
    Err(format!("{server} URL must start with http:// or https://").into())
}

/// `None`: the saved one is meant.
fn typed_token(typed: &str) -> Option<String> {
    Some(typed.trim().to_string()).filter(|t| !t.is_empty())
}

/// Applies `f` to a copy of the config and saves it; nothing is written when
/// `f` fails or changes nothing.
fn update_config(
    config_path: &Path,
    current: &Config,
    f: impl FnOnce(&mut Config) -> Result<(), CmdError>,
) -> Result<Config, CmdError> {
    let mut cfg = current.clone();
    f(&mut cfg)?;
    if cfg != *current {
        config::save_config(config_path, &cfg).map_err(|e| CmdError::from(e.to_string()))?;
    }
    Ok(cfg)
}

/// Checks the saved URL, token and TLS flag and persists nothing. Holds
/// `st.connect`, so it runs after a connect in progress and checks what that
/// connect saved. On success the checked client becomes the shared one; on
/// failure the cached client is left as it is.
async fn check_saved<F, Fut>(
    st: &Arc<AppState>,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
    check: F,
) -> Result<(), CmdError>
where
    F: FnOnce(Arc<JiraClient>) -> Fut,
    Fut: std::future::Future<Output = Result<(), JiraError>>,
{
    let _connect = st.connect.lock().await;
    let (url, insecure) = {
        let cfg = lock(&st.config);
        (cfg.jira_url.trim().to_string(), cfg.jira_insecure_tls)
    };
    if url.is_empty() {
        return Err(CmdError::not_configured());
    }
    let token = blocking(move || Ok(saved_token()))
        .await?
        .filter(|t| !t.is_empty())
        .ok_or_else(CmdError::not_configured)?;
    let client = Arc::new(JiraClient::new(url, token, insecure));
    check(client.clone()).await?;
    *st.jira.lock().await = Some(client);
    Ok(())
}

/// Runs `update_config` on the shared config and stores the result.
pub(crate) async fn update_shared(
    st: Arc<AppState>,
    f: impl FnOnce(&mut Config) -> Result<(), CmdError> + Send + 'static,
) -> Result<(), CmdError> {
    blocking(move || {
        let mut guard = lock(&st.config);
        let cfg = update_config(&config::config_path(), &guard, f)?;
        *guard = cfg;
        Ok(())
    })
    .await
}

/// Waits out a burst of watcher events: returns after `quiet` with no event,
/// or `max` after the burst started, whichever comes first (or when the
/// channel closes).
fn wait_burst<T>(
    rx: &std::sync::mpsc::Receiver<T>,
    quiet: std::time::Duration,
    max: std::time::Duration,
) {
    let deadline = std::time::Instant::now() + max;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || rx.recv_timeout(quiet.min(left)).is_err() {
            return;
        }
    }
}

/// The shared Jira client, created on first use. The Keychain is read
/// without holding the client mutex.
async fn jira_client(state: &AppState) -> Result<Arc<JiraClient>, CmdError> {
    jira_connection(state, || config::get_token(config::JIRA_TOKEN)).await
}

async fn jira_connection(
    state: &AppState,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
) -> Result<Arc<JiraClient>, CmdError> {
    if let Some(c) = state.jira.lock().await.clone() {
        return Ok(c);
    }
    let saved = || {
        let cfg = lock(&state.config);
        (cfg.jira_url.trim().to_string(), cfg.jira_insecure_tls)
    };
    let (url, insecure_tls) = saved();
    if url.is_empty() {
        return Err(CmdError::not_configured());
    }
    let token = blocking(move || Ok(saved_token()))
        .await?
        .ok_or_else(CmdError::not_configured)?;
    let mut guard = state.jira.lock().await;
    // Changed meanwhile: the token may be for the new address.
    if guard.is_none() && saved() != (url.clone(), insecure_tls) {
        return Err("The connection to Jira is being changed".to_string().into());
    }
    Ok(guard
        .get_or_insert_with(|| Arc::new(JiraClient::new(url, token, insecure_tls)))
        .clone())
}

/// The connection to Bitbucket, made on first use; `None` when none is set up.
async fn bitbucket(state: &AppState) -> Result<Option<Arc<Bitbucket>>, CmdError> {
    connection(state, || config::get_token(config::BITBUCKET_TOKEN)).await
}

async fn connection(
    state: &AppState,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
) -> Result<Option<Arc<Bitbucket>>, CmdError> {
    if let Some(client) = state.bitbucket.lock().await.clone() {
        return Ok(Some(client));
    }
    let saved = || {
        let cfg = lock(&state.config);
        (cfg.bitbucket_url.clone(), cfg.bitbucket_insecure_tls)
    };
    let (url, insecure) = saved();
    if url.is_empty() {
        return Ok(None);
    }
    // Not under the lock: macOS may ask the user first.
    let token = blocking(move || Ok(saved_token())).await?.ok_or_else(|| {
        CmdError::from("The Bitbucket token could not be read from the Keychain".to_string())
    })?;
    let mut guard = state.bitbucket.lock().await;
    if guard.is_none() && saved() == (url.clone(), insecure) {
        *guard = Some(Arc::new(Bitbucket::new(&url, token, insecure)));
    }
    Ok(guard.clone())
}

/// What is known of Bitbucket without asking it or the Keychain.
async fn known_site(state: &AppState) -> Option<Site> {
    if let Some(client) = state.bitbucket.lock().await.as_ref() {
        return Some(client.site());
    }
    let base = lock(&state.config).bitbucket_url.clone();
    let prs = Vec::new();
    (!base.is_empty()).then_some(Site { base, prs })
}

/// Saves the connection once the server took the token. Without a new token the
/// saved one is used, but never for another address.
async fn apply_bitbucket(
    st: &Arc<AppState>,
    config_path: PathBuf,
    url: &str,
    token: &str,
    insecure: bool,
    saved_token: impl FnOnce() -> Option<String> + Send + 'static,
    set_token: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
) -> Result<(), CmdError> {
    let _connect = st.connect.lock().await;
    let url = server_url("Bitbucket", url)?;
    let new = typed_token(token);
    let saved_url = lock(&st.config).bitbucket_url.clone();
    let token = token_for(&url, &saved_url, new.clone(), saved_token).await?;
    let token = token.ok_or_else(|| CmdError::from("Enter a token for this server".to_string()))?;
    let client = Bitbucket::new(&url, token, insecure);
    client.check().await?;
    let put = move |c: &mut Config, url: &str| {
        c.bitbucket_url = url.to_string();
        c.bitbucket_insecure_tls = insecure;
    };
    let restore = |c: &mut Config, old: &Config| {
        c.bitbucket_url = old.bitbucket_url.clone();
        c.bitbucket_insecure_tls = old.bitbucket_insecure_tls;
    };
    let moved = url != saved_url;
    let saved = save_connection(st, config_path, url, moved, new, set_token, put, restore).await;
    let mut guard = st.bitbucket.lock().await;
    if saved.is_ok() {
        *guard = Some(Arc::new(client));
    } else if lock(&st.config).bitbucket_url != saved_url {
        *guard = None;
    }
    saved
}

// ---- Tauri commands ----

/// An empty `token`: the saved one.
#[tauri::command]
pub async fn connect_bitbucket(
    state: Shared<'_>,
    url: String,
    token: String,
    insecure_tls: bool,
) -> Result<(), CmdError> {
    apply_bitbucket(
        state.inner(),
        config::config_path(),
        &url,
        &token,
        insecure_tls,
        || config::get_token(config::BITBUCKET_TOKEN),
        |t| config::set_token(config::BITBUCKET_TOKEN, t),
    )
    .await
}

/// Forgets the address and the token.
#[tauri::command]
pub async fn disconnect_bitbucket(state: Shared<'_>) -> Result<(), CmdError> {
    let _connect = state.connect.lock().await;
    let mut guard = state.bitbucket.lock().await;
    *guard = None;
    blocking(|| Ok(config::delete_token(config::BITBUCKET_TOKEN)?)).await?;
    update_shared(state.inner().clone(), |c| {
        c.bitbucket_url = String::new();
        c.bitbucket_insecure_tls = false;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn get_settings(state: Shared<'_>) -> Result<SettingsDto, CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        Ok(settings_dto(
            &lock(&st.config),
            config::get_token(config::JIRA_TOKEN).is_some(),
        ))
    })
    .await
}

#[tauri::command]
pub async fn connect_jira(
    state: Shared<'_>,
    jira_url: String,
    token: Option<String>,
    jira_insecure_tls: bool,
) -> Result<(), CmdError> {
    apply_jira(
        state.inner(),
        config::config_path(),
        &jira_url,
        token.as_deref(),
        jira_insecure_tls,
        || config::get_token(config::JIRA_TOKEN),
        |client| async move { client.sprint_field_id().await.map(|_| ()) },
        |t| config::set_token(config::JIRA_TOKEN, t),
    )
    .await
}

#[tauri::command]
pub async fn check_jira(state: Shared<'_>) -> Result<(), CmdError> {
    check_saved(
        state.inner(),
        || config::get_token(config::JIRA_TOKEN),
        |client| async move { client.sprint_field_id().await.map(|_| ()) },
    )
    .await
}

#[tauri::command]
pub async fn set_repo_root(state: Shared<'_>, repo_root: String) -> Result<(), CmdError> {
    update_shared(state.inner().clone(), move |c| {
        c.repo_root = Some(PathBuf::from(repo_root));
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn set_agent_env(state: Shared<'_>, agent_env: Vec<EnvVar>) -> Result<(), CmdError> {
    update_shared(state.inner().clone(), move |c| {
        c.agent_env = env_map(agent_env)?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn set_status_order(
    state: Shared<'_>,
    status_order: Vec<String>,
) -> Result<(), CmdError> {
    update_shared(state.inner().clone(), move |c| {
        c.status_order = clean_status_order(status_order);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn add_day_off(
    state: Shared<'_>,
    from: String,
    to: String,
    label: String,
) -> Result<Vec<config::DayOff>, CmdError> {
    update_shared(state.inner().clone(), move |c| {
        add_day_off_to(&mut c.days_off, &from, &to, &label)
    })
    .await?;
    Ok(lock(&state.config).days_off.clone())
}

/// Returns the days off left, so the Planning tab redraws without asking
/// Jira again (as does `add_day_off`).
#[tauri::command]
pub async fn remove_day_off(
    state: Shared<'_>,
    from: String,
    to: String,
) -> Result<Vec<config::DayOff>, CmdError> {
    update_shared(state.inner().clone(), move |c| {
        remove_day_off_from(&mut c.days_off, &from, &to);
        Ok(())
    })
    .await?;
    Ok(lock(&state.config).days_off.clone())
}

/// What the Planning tab computes from: the active sprint, its issues with
/// their history, and the user's days off.
#[derive(Serialize, Debug, TS)]
#[ts(export)]
pub struct Planning {
    pub sprint: Option<Sprint>,
    pub issues: Vec<PlanIssue>,
    pub days_off: Vec<config::DayOff>,
}

#[tauri::command]
pub async fn get_planning(state: Shared<'_>) -> Result<Planning, CmdError> {
    let client = jira_client(&state).await?;
    let (sprint, issues) = client.fetch_planning().await?;
    Ok(Planning {
        sprint,
        issues,
        days_off: lock(&state.config).days_off.clone(),
    })
}

#[tauri::command]
pub async fn get_board(app: AppHandle, state: Shared<'_>) -> Result<Board, CmdError> {
    let client = jira_client(&state).await?;
    let mut board = client.fetch_board().await?;
    board.status_order = lock(&state.config).status_order.clone();
    let tasks: Vec<BoardTask> = board.issues.iter().map(BoardTask::from).collect();
    lock(&state.board).clone_from(&board.issues);
    state.pipelines.observe(&board.issues);
    let st = state.inner().clone();
    // In the background: the board answers without waiting for Jira lookups.
    tauri::async_runtime::spawn_blocking(move || {
        st.analysis.observe(&tasks, analysis_deps(app, st.clone()));
    });
    Ok(board)
}

#[tauri::command]
pub async fn get_analysis_states(
    state: Shared<'_>,
    keys: Vec<String>,
) -> Result<HashMap<String, AnalysisSummary>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(st.analysis.summaries(&keys))).await
}

#[tauri::command]
pub async fn get_analysis_state(
    state: Shared<'_>,
    key: String,
) -> Result<Option<AnalysisState>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(st.analysis.state(&key)?)).await
}

#[tauri::command]
pub async fn get_analysis(state: Shared<'_>, key: String) -> Result<AnalysisView, CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let cfg = lock(&st.config).clone();
        Ok(st.analysis.view(&key, &cfg)?)
    })
    .await
}

#[tauri::command]
pub async fn run_analysis(app: AppHandle, state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(st.analysis.run_now(analysis_deps(app, st.clone()), &key)?)).await
}

#[tauri::command]
pub async fn cancel_analysis(
    app: AppHandle,
    state: Shared<'_>,
    key: String,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let deps = analysis_deps(app, st.clone());
        Ok(st.analysis.cancel(deps.as_ref(), &key)?)
    })
    .await
}

#[tauri::command]
pub async fn get_issue_details(state: Shared<'_>, key: String) -> Result<IssueDetails, CmdError> {
    let client = jira_client(&state).await?;
    Ok(client
        .fetch_issue_details(&key)
        .await
        .map_err(|e| e.to_string())?)
}

#[tauri::command]
pub async fn get_session_summaries(
    state: Shared<'_>,
    keys: Vec<String>,
) -> Result<HashMap<String, SessionSummary>, CmdError> {
    let st = state.inner().clone();
    blocking(move || Ok(session_summaries(&st, &keys))).await
}

/// Explicit rescan (called when a task panel opens).
#[tauri::command]
pub async fn refresh_sessions(app: AppHandle, state: Shared<'_>) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        refresh_index(&app, &st);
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
pub async fn code_index_status(state: Shared<'_>) -> Result<CodeIndexStatus, CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let repos = repos_for(&lock(&st.config));
        Ok(CodeIndexStatus {
            indexing: indexing_now(&st.indexing),
            ..code_index::status(&config::home_dir(), &config::augmented_path(), &repos)
        })
    })
    .await
}

#[tauri::command]
pub async fn code_index_repos(
    app: AppHandle,
    state: Shared<'_>,
    names: Vec<String>,
) -> Result<(), CmdError> {
    let st = state.inner().clone();
    blocking(move || {
        let _guard = claim_indexing(&st.indexing)?;
        let bin = code_index::find_binary_default()
            .ok_or_else(|| "codebase-memory-mcp is not installed".to_string())?;
        let repos = repos_for(&lock(&st.config));
        index_repos(&bin, &repos, &names, |p| {
            let _ = app.emit("code-index-progress", p);
        });
        Ok(())
    })
    .await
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

fn task_repos(key: &str) -> Result<Vec<TaskRepo>, CmdError> {
    safe_component(key)?;
    Ok(worktree::task_repos(&config::worktrees_root().join(key)))
}

/// The worktree `dir` of the task `key`.
fn task_worktree(key: &str, dir: &str) -> Result<PathBuf, CmdError> {
    task_repos(key)?
        .into_iter()
        .find(|r| r.dir == dir)
        .map(|r| r.path)
        .ok_or_else(|| CmdError::from(format!("{dir} is no longer in the task's folder")))
}

#[tauri::command]
pub async fn list_task_repos(key: String) -> Result<Vec<TaskRepo>, CmdError> {
    blocking(move || task_repos(&key)).await
}

#[tauri::command]
pub async fn get_changes(
    key: String,
    dir: String,
    scope: Scope,
    base: Option<String>,
) -> Result<Changes, CmdError> {
    blocking(move || {
        let repo = task_worktree(&key, &dir)?;
        Ok(review::changes(&repo, &scope, base.as_deref())?)
    })
    .await
}

/// `from` and `to` as `get_changes` gave them.
#[tauri::command]
pub async fn get_file_diff(
    key: String,
    dir: String,
    from: String,
    to: Option<String>,
    path: String,
    old_path: Option<String>,
) -> Result<FileDiff, CmdError> {
    blocking(move || {
        let repo = task_worktree(&key, &dir)?;
        let (to, old) = (to.as_deref(), old_path.as_deref());
        Ok(review::file_diff(&repo, &from, to, &path, old)?)
    })
    .await
}

#[tauri::command]
pub async fn get_file_id(key: String, dir: String, path: String) -> Result<FileId, CmdError> {
    blocking(move || Ok(review::file_id(&task_worktree(&key, &dir)?, &path)?)).await
}

/// `targets`: where the user wants a branch's pull request to go, by its `id`.
#[tauri::command]
pub async fn get_pulls(
    state: Shared<'_>,
    key: String,
    targets: HashMap<String, String>,
) -> Result<Vec<RepoPulls>, CmdError> {
    let site = known_site(&state).await;
    blocking(move || {
        let repos = task_repos(&key)?;
        Ok(pulls::read(&repos, &key, &targets, site.as_ref()))
    })
    .await
}

/// Asks Bitbucket for the pull requests of the task's branches, for
/// `get_pulls` to tell; what failed, by the repository's path.
#[tauri::command]
pub async fn load_pull_requests(
    state: Shared<'_>,
    key: String,
) -> Result<HashMap<PathBuf, CmdError>, CmdError> {
    let Some(client) = bitbucket(&state).await? else {
        return Ok(HashMap::new());
    };
    let site = client.site();
    let sources = blocking(move || Ok(pulls::sources(&task_repos(&key)?, &key, &site))).await?;
    let mut asked = Vec::new();
    for s in sources {
        // The staging branch has everyone's.
        let own = s.branches.into_iter().map(|b| (b, false));
        for (from, only_open) in own.chain(s.staging.map(|b| (b, true))) {
            let (client, path) = (client.clone(), s.path.clone());
            let (project, slug) = (s.origin.project.clone(), s.origin.slug.clone());
            asked.push(async move {
                let failed = client.load(&project, &slug, &from, only_open).await.err()?;
                Some((path, CmdError::from(failed)))
            });
        }
    }
    let failed = futures_util::stream::iter(asked).buffer_unordered(BITBUCKET_REQUESTS);
    Ok(failed.filter_map(|f| async { f }).collect().await)
}

/// The connection and the repository's place there, for a repository of the
/// task.
async fn task_origin(
    state: &AppState,
    key: String,
    repo: PathBuf,
) -> Result<(Arc<Bitbucket>, pulls::Origin), CmdError> {
    let client = bitbucket(state).await?;
    let client =
        client.ok_or_else(|| CmdError::from("Connect Bitbucket in Settings".to_string()))?;
    let origin = blocking(move || {
        check_task_repo(&task_repos(&key)?, &repo)?;
        Ok(pulls::origin_of(&repo))
    })
    .await?;
    let origin = origin.filter(|o| client.site().is_at(&o.host));
    let origin =
        origin.ok_or_else(|| CmdError::from("origin is not on this Bitbucket".to_string()))?;
    Ok((client, origin))
}

fn check_task_repo(trees: &[TaskRepo], repo: &Path) -> Result<(), CmdError> {
    if trees.iter().any(|r| r.repo == repo) {
        return Ok(());
    }
    Err("The repository is no longer in the task".to_string().into())
}

/// What to put into the form of a new pull request.
#[tauri::command]
pub async fn draft_pull_request(
    state: Shared<'_>,
    issue: Issue,
    repo: PathBuf,
    from: String,
    to: String,
    promotion: bool,
) -> Result<Draft, CmdError> {
    let (client, origin) = task_origin(&state, issue.key.clone(), repo.clone()).await?;
    let (project, slug) = (&origin.project, &origin.slug);
    let reviewers = client.default_reviewers(project, slug, &from, &to).await;
    let (title, description) = blocking(move || {
        let task = (!promotion).then_some((issue.key.as_str(), issue.summary.as_str()));
        Ok(pulls::draft::text(&repo, &from, &to, task)?)
    })
    .await?;
    let (reviewers, reviewers_error) = match reviewers {
        Ok(all) => (all, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    Ok(Draft {
        title,
        description,
        reviewers,
        reviewers_error,
    })
}

/// Only behind the user's click, with what stood in the form.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_pull_request(
    state: Shared<'_>,
    key: String,
    repo: PathBuf,
    from: String,
    to: String,
    promotion: bool,
    title: String,
    description: String,
    reviewers: Vec<String>,
) -> Result<(), CmdError> {
    let (client, origin) = task_origin(&state, key, repo).await?;
    let new = NewPr {
        from: &from,
        to: &to,
        title: &title,
        description: &description,
        reviewers: &reviewers,
    };
    Ok(client
        .create(&origin.project, &origin.slug, &new, promotion)
        .await?)
}

/// Only behind the user's click. `tip`: the commit the user saw.
#[tauri::command]
pub async fn push_branch(
    key: String,
    repo: PathBuf,
    branch: String,
    remote: String,
    tip: String,
) -> Result<(), CmdError> {
    blocking(move || {
        let trees = task_repos(&key)?;
        check_task_repo(&trees, &repo)?;
        let place = pulls::worktree_of(&trees, &repo, &branch)?.unwrap_or(&repo);
        pulls::push::push(place, &branch, &remote, &tip)
    })
    .await
}

/// Only behind the user's click: fetches `origin` of the task's repositories,
/// and tells what failed, by the repository's path.
#[tauri::command]
pub async fn fetch_task_repos(key: String) -> Result<HashMap<PathBuf, CmdError>, CmdError> {
    blocking(move || {
        let repos: std::collections::BTreeSet<PathBuf> =
            task_repos(&key)?.into_iter().map(|r| r.repo).collect();
        Ok(pulls::push::fetch_all(repos))
    })
    .await
}

#[tauri::command]
pub async fn open_in_jira(app: AppHandle, state: Shared<'_>, key: String) -> Result<(), CmdError> {
    let url = jira_browse_url(&lock(&state.config).jira_url, &key)?;
    open_external(&app, url)
}

#[tauri::command]
pub async fn open_url(app: AppHandle, url: String) -> Result<(), CmdError> {
    if !open_url_scheme_allowed(&url) {
        return Err("Unsupported link".to_string().into());
    }
    open_external(&app, url)
}

pub(crate) fn open_external(app: &AppHandle, url: String) -> Result<(), CmdError> {
    Ok(app
        .opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())?)
}

// ---- task analysis ----

/// After a failed lookup a key is not asked again for this long, so a Jira
/// outage does not turn every board poll into a request per edited task.
const LOOKUP_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// When each key's lookup last failed.
#[derive(Default)]
struct FailedLookups(Mutex<HashMap<String, Instant>>);

impl FailedLookups {
    /// `f`, unless it failed for `key` within `LOOKUP_BACKOFF`.
    fn run<T>(&self, key: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        if lock(&self.0)
            .get(key)
            .is_some_and(|t| t.elapsed() < LOOKUP_BACKOFF)
        {
            return Err("The last Jira lookup failed; retrying later".into());
        }
        let r = f();
        let mut failed = lock(&self.0);
        if r.is_ok() {
            failed.remove(key);
        } else {
            failed.insert(key.to_string(), Instant::now());
        }
        r
    }
}

/// The analysis runner's view of the app: config, Jira, `claude`, events.
struct AppEnv {
    app: AppHandle,
    state: Arc<AppState>,
}

pub fn analysis_deps(app: AppHandle, state: Arc<AppState>) -> Deps {
    Arc::new(AppEnv { app, state })
}

impl Env for AppEnv {
    fn config(&self) -> Config {
        lock(&self.state.config).clone()
    }

    fn context(&self, key: &str) -> Result<TaskContext, String> {
        tauri::async_runtime::block_on(async {
            let client = jira_client(&self.state).await.map_err(|e| e.message)?;
            client
                .fetch_task_context(key)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn summary_description(&self, key: &str) -> Result<(String, String), String> {
        self.state.failed_lookups.run(key, || {
            tauri::async_runtime::block_on(async {
                let client = jira_client(&self.state).await.map_err(|e| e.message)?;
                client
                    .fetch_summary_description(key)
                    .await
                    .map_err(|e| e.to_string())
            })
        })
    }

    fn emit(&self, state: &AnalysisState) {
        let _ = self.app.emit("analysis-progress", state);
    }

    fn queue_changed(&self) {
        let _ = self.app.emit("analysis-queue", ());
    }

    fn finished(&self, key: &str) {
        self.state.pipelines.analysis_done(key);
    }

    fn run_claude(
        &self,
        call: &ClaudeCall,
        cancel: &Cancel,
        on_event: &mut dyn FnMut(&Event),
    ) -> Result<RunResult, String> {
        let bin = crate::launch::find_claude().ok_or(agent::CLAUDE_NOT_FOUND)?;
        let env = self.config().agent_env;
        let spec = agent::RunSpec {
            bin: &bin,
            args: call.args,
            cwd: call.cwd,
            env: &env,
            timeout: call.timeout,
            grace: agent::GRACE,
            log: call.log,
        };
        agent::run(&spec, cancel, on_event)
    }

    fn index(&self) -> Vec<IndexedProject> {
        code_index::find_binary_default()
            .and_then(|bin| code_index::indexed_projects(&bin).ok())
            .unwrap_or_default()
    }

    fn claude_json(&self) -> String {
        code_index::read_claude_json(&config::home_dir())
    }
}

// ---- background indexing ----

/// Watches `~/.claude/projects`; after a 500 ms quiet period (at most 2 s
/// after the first event of a burst) refreshes the index, which emits
/// `sessions-changed`. Silently skipped if the dir is absent.
pub fn start_watcher(app: AppHandle, state: Arc<AppState>) {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc;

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
            wait_burst(&rx, Duration::from_millis(500), Duration::from_secs(2));
            refresh_index(&app, &state);
        }
    });
}

/// Window focus: rescan sessions, notify the UI, and start the watcher if it
/// could not start earlier (e.g. `~/.claude/projects` did not exist yet).
pub fn on_focus(app: AppHandle, state: Arc<AppState>) {
    std::thread::spawn(move || {
        refresh_index(&app, &state);
        if !state.watching.load(Ordering::SeqCst) {
            start_watcher(app, state);
        }
    });
}

#[cfg(test)]
mod tests;
