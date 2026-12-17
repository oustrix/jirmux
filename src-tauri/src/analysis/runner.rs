//! The analysis queue: which tasks wait, which run, and one run from Jira
//! context to the result file.
//!
//! Locks, always taken in this order and never held across a `claude` run or
//! a Jira call:
//! 1. `files` — every read-modify-write of a `<KEY>.json` (and the emit that
//!    reports it, so events leave in the order the states were saved);
//! 2. `inner` — the queue and the running set.
//!
//! A running task's state file is written only by its run; others (observe,
//! enqueue, cancel) leave a `Queued`/`Running` state alone and let the run's
//! finish settle it.

use super::agent::{self, Cancel, Event, RunResult, Step};
use super::context::{self, History};
use super::prompt::{self, Selection};
use super::render;
use super::schedule::{self, Seen};
use super::store::{AnalysisState, Stage, Status, Store};
use crate::code_index::IndexedProject;
use crate::commands::safe_component;
use crate::config::{self, Config, lock};
use crate::jira::{Issue, TaskContext};
use crate::worktree::{self, Repo, canon};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};
use ts_rs::TS;

const NO_REPO_ROOT: &str = "Choose a repository root in Settings to analyse tasks";
/// How long `shutdown` waits for the runs to kill their process groups.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
/// After a failed Jira lookup a task's change is not checked again for this long.
const CONTEXT_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// What a run takes from the outside world; faked in tests.
pub trait Env: Send + Sync {
    fn config(&self) -> Config;
    fn context(&self, key: &str) -> Result<TaskContext, String>;
    fn emit(&self, state: &AnalysisState);
    fn run_claude(
        &self,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
        log: &Path,
        cancel: &Cancel,
        on_event: &mut dyn FnMut(&Event),
    ) -> Result<RunResult, String>;
    /// Projects of the code index; empty when the binary is missing or the
    /// listing fails.
    fn index(&self) -> Vec<IndexedProject>;
    /// Contents of `~/.claude.json`, empty when absent.
    fn claude_json(&self) -> String;
}

pub type Deps = Arc<dyn Env>;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct AnalysisSummary {
    pub status: Status,
    pub outdated: bool,
    pub has_result: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct AnalysisView {
    pub state: Option<AnalysisState>,
    /// The result rendered to sanitized HTML.
    pub html: Option<String>,
    /// Tasks ahead in the queue; `None` when not queued.
    pub queue_position: Option<u32>,
    /// Without a repository root nothing can be analysed.
    pub repo_root_set: bool,
    /// Automatic analysis (`analysis.enabled`); manual runs work either way.
    pub auto_enabled: bool,
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<String>,
    /// A cancelled run stays here until it has finished; meanwhile the same
    /// key may wait in `queue` (re-run) but is not started twice.
    running: HashMap<String, Cancel>,
    /// Running keys the user cancelled (not the board): their run ends
    /// `Cancelled` for good.
    user_cancelled: HashSet<String>,
    /// Retryable tasks (`schedule::retryable`) found at startup; the first
    /// board that has them gives them one more try.
    retry_at_start: HashSet<String>,
    /// When the Jira lookup for a task's change last failed.
    context_failed: HashMap<String, Instant>,
}

pub struct Runner {
    store: Store,
    worktrees_root: PathBuf,
    files: Mutex<()>,
    inner: Mutex<Inner>,
    /// Held by the one `observe` in progress; another one is skipped.
    observing: Mutex<()>,
    stopped: AtomicBool,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn active(s: &AnalysisState) -> bool {
    matches!(s.status, Status::Queued | Status::Running)
}

/// Runs start on their own (board changes, app start) only with this.
fn auto(cfg: &Config) -> bool {
    cfg.analysis.enabled && cfg.repo_root.is_some()
}

impl Runner {
    pub fn new(store: Store, worktrees_root: PathBuf) -> Self {
        Runner {
            store,
            worktrees_root,
            files: Mutex::new(()),
            inner: Mutex::new(Inner::default()),
            observing: Mutex::new(()),
            stopped: AtomicBool::new(false),
        }
    }

    fn state_or_new(&self, key: &str) -> AnalysisState {
        self.store.load(key).unwrap_or_else(|| AnalysisState {
            key: key.to_string(),
            ..Default::default()
        })
    }

    fn save(&self, env: &dyn Env, st: &AnalysisState) {
        let _ = self.store.save(st);
        env.emit(st);
    }

    /// The analysis files store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Puts `key` in the queue once (`front` moves it to the head) and marks
    /// it `Queued`; the previous result's repositories and metrics stay
    /// until the run starts. A running key is only queued: its run's finish
    /// writes the state.
    pub fn enqueue(&self, env: &dyn Env, key: &str, front: bool) -> Result<(), String> {
        self.enqueue_seen(env, key, front, None)
    }

    /// `enqueue`, also recording the board's `updated` the run will answer.
    /// Only a front (manual) enqueue may wait behind a run of the same key.
    fn enqueue_seen(
        &self,
        env: &dyn Env,
        key: &str,
        front: bool,
        seen_updated: Option<&str>,
    ) -> Result<(), String> {
        safe_component(key)?;
        let _files = lock(&self.files);
        let running = {
            let mut inner = lock(&self.inner);
            let running = inner.running.contains_key(key);
            if running && !front {
                return Ok(());
            }
            if let Some(i) = inner.queue.iter().position(|k| k == key) {
                if front {
                    inner.queue.remove(i);
                    inner.queue.push_front(key.to_string());
                }
            } else if front {
                inner.queue.push_front(key.to_string());
            } else {
                inner.queue.push_back(key.to_string());
            }
            running
        };
        if !running {
            // A new task has no state yet: the default status is `Queued`
            // too, but the file must exist for the UI and the next start.
            let saved = self.store.load(key);
            let seen_changes = seen_updated
                .is_some_and(|u| saved.as_ref().and_then(|s| s.seen_updated.as_deref()) != Some(u));
            if seen_changes || saved.as_ref().is_none_or(|s| s.status != Status::Queued) {
                let mut st = saved.unwrap_or_else(|| AnalysisState {
                    key: key.to_string(),
                    ..Default::default()
                });
                st.status = Status::Queued;
                st.cancelled_by_user = false;
                st.stage = None;
                st.error = None;
                if let Some(u) = seen_updated {
                    st.seen_updated = Some(u.to_string());
                }
                self.save(env, &st);
            }
        }
        Ok(())
    }

    /// The user's Cancel: takes `key` out of the queue and cancels its run,
    /// if any. The board does not retry it (`schedule::retryable`); only a
    /// manual run or a To Do edit (after the debounce) runs it again.
    pub fn cancel(&self, env: &dyn Env, key: &str) -> Result<(), String> {
        self.cancel_as(env, key, true)
    }

    fn cancel_as(&self, env: &dyn Env, key: &str, by_user: bool) -> Result<(), String> {
        safe_component(key)?;
        let _files = lock(&self.files);
        let (dequeued, running) = {
            let mut inner = lock(&self.inner);
            let before = inner.queue.len();
            inner.queue.retain(|k| k != key);
            let running = inner.running.get(key).inspect(|c| c.cancel()).is_some();
            if running && by_user {
                inner.user_cancelled.insert(key.to_string());
            }
            (inner.queue.len() != before, running)
        };
        if dequeued && !running {
            let mut st = self.state_or_new(key);
            st.status = Status::Cancelled;
            st.cancelled_by_user = by_user;
            st.stage = None;
            self.save(env, &st);
        }
        Ok(())
    }

    /// Manual run: cancels a run in progress and puts the task first.
    pub fn rerun(&self, env: &dyn Env, key: &str) -> Result<(), String> {
        safe_component(key)?;
        if let Some(c) = lock(&self.inner).running.get(key) {
            c.cancel();
        }
        self.enqueue(env, key, true)
    }

    /// Cancels every queued or running task not in `keys`.
    pub fn retain(&self, env: &dyn Env, keys: &HashSet<String>) {
        let gone: Vec<String> = {
            let inner = lock(&self.inner);
            inner
                .queue
                .iter()
                .chain(inner.running.keys())
                .filter(|k| !keys.contains(*k))
                .cloned()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect()
        };
        for k in gone {
            let _ = self.cancel_as(env, &k, false);
        }
    }

    /// Starts queued tasks while fewer than `concurrency` run.
    pub fn pump(self: &Arc<Self>, deps: Deps) {
        let limit = deps.config().analysis.concurrency.max(1) as usize;
        let mut inner = lock(&self.inner);
        // Read under `inner`, where `shutdown` sets it: no run starts after
        // `shutdown` has cancelled the running ones.
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        while inner.running.len() < limit {
            let Some(i) = inner
                .queue
                .iter()
                .position(|k| !inner.running.contains_key(k))
            else {
                break;
            };
            let key = inner.queue.remove(i).unwrap_or_default();
            let cancel = Cancel::default();
            inner.running.insert(key.clone(), cancel.clone());
            let (runner, deps) = (self.clone(), deps.clone());
            std::thread::spawn(move || runner.run_one(deps, key, cancel));
        }
    }

    /// Queues again what was queued or running when the app last quit, and
    /// starts it when automatic analysis is on (else it waits, `Queued`).
    /// Runs that ended without a result get one more try at the first board.
    pub fn startup(self: &Arc<Self>, deps: Deps) {
        for st in self.store.load_all() {
            if active(&st) {
                let _ = self.enqueue(deps.as_ref(), &st.key, false);
            } else if schedule::retryable(&st) {
                lock(&self.inner).retry_at_start.insert(st.key);
            }
        }
        if auto(&deps.config()) {
            self.pump(deps);
        }
    }

    /// Stops starting runs, cancels the running ones and waits a little for
    /// them to kill their process groups. Their states are left `Queued`.
    pub fn shutdown(&self) {
        {
            let inner = lock(&self.inner);
            self.stopped.store(true, Ordering::SeqCst);
            for c in inner.running.values() {
                c.cancel();
            }
        }
        let until = Instant::now() + SHUTDOWN_WAIT;
        while !lock(&self.inner).running.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Reacts to a fresh board: new tasks, edited tasks, tasks that left it.
    /// One at a time; a concurrent call returns at once.
    pub fn observe(self: &Arc<Self>, issues: &[Issue], deps: Deps) {
        let _one = match self.observing.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let cfg = deps.config();
        let env = deps.as_ref();
        let keys: HashSet<String> = issues.iter().map(|i| i.key.clone()).collect();
        self.retain(env, &keys);
        // Without a repository root every run would fail and leave a state
        // that keeps the task from being analysed once the root is set.
        if auto(&cfg) {
            let t = now();
            for issue in issues.iter().filter(|i| safe_component(&i.key).is_ok()) {
                self.observe_one(env, issue, t, cfg.analysis.debounce_min);
            }
            // Retries at start are for tasks on the first board only.
            lock(&self.inner).retry_at_start.clear();
            self.pump(deps);
        }
    }

    fn observe_one(&self, env: &dyn Env, issue: &Issue, now: i64, debounce_min: u64) {
        let key = &issue.key;
        let first_since_start = lock(&self.inner).retry_at_start.remove(key);
        let seen = schedule::on_board(
            self.store.load(key).as_ref(),
            &issue.status_category,
            &issue.updated,
            first_since_start,
        );
        match seen {
            Seen::Nothing => {}
            Seen::Enqueue => {
                let _ = self.enqueue_seen(env, key, false, Some(&issue.updated));
                return;
            }
            Seen::NeedHash => {
                if lock(&self.inner)
                    .context_failed
                    .get(key)
                    .is_some_and(|t| t.elapsed() < CONTEXT_BACKOFF)
                {
                    return;
                }
                let ctx = env.context(key);
                let mut inner = lock(&self.inner);
                let Ok(ctx) = ctx else {
                    inner.context_failed.insert(key.clone(), Instant::now());
                    return;
                };
                inner.context_failed.remove(key);
                drop(inner);
                let hash = schedule::task_hash(&ctx.summary, &ctx.description);
                let _files = lock(&self.files);
                // Re-read: a run may have started during the Jira call.
                let Some(mut st) = self.store.load(key).filter(|s| !active(s)) else {
                    return;
                };
                schedule::on_hash(&mut st, &issue.status_category, &issue.updated, &hash, now);
                self.save(env, &st);
            }
        }
        if self
            .store
            .load(key)
            .is_some_and(|s| schedule::due(&s, now, debounce_min))
        {
            let _ = self.enqueue(env, key, false);
        }
    }

    pub fn summaries(&self) -> HashMap<String, AnalysisSummary> {
        self.store
            .load_all()
            .into_iter()
            .filter(|s| safe_component(&s.key).is_ok())
            .map(|s| {
                let summary = AnalysisSummary {
                    status: s.status,
                    outdated: s.outdated,
                    has_result: self.store.has_result(&s.key),
                };
                (s.key, summary)
            })
            .collect()
    }

    pub fn view(&self, key: &str, cfg: &Config) -> Result<AnalysisView, String> {
        safe_component(key)?;
        let queue_position = lock(&self.inner)
            .queue
            .iter()
            .position(|k| k == key)
            .map(|i| i as u32);
        Ok(AnalysisView {
            state: self.store.load(key),
            html: self.store.read_result(key).map(|md| render::to_html(&md)),
            queue_position,
            repo_root_set: cfg.repo_root.is_some(),
            auto_enabled: cfg.analysis.enabled,
        })
    }

    fn run_one(self: Arc<Self>, deps: Deps, key: String, cancel: Cancel) {
        let env = deps.as_ref();
        let mut st = {
            let _files = lock(&self.files);
            let mut st = self.state_or_new(&key);
            st.status = Status::Running;
            st.cancelled_by_user = false;
            st.stage = Some(Stage::Context);
            st.started_at = Some(now());
            st.finished_at = None;
            st.turns = 0;
            st.tokens_in = 0;
            st.tokens_out = 0;
            st.error = None;
            // The run answers whatever change was pending.
            st.pending_hash = None;
            st.pending_since = None;
            self.save(env, &st);
            st
        };
        let outcome = self.analyse(env, &mut st, &cancel);
        {
            let _files = lock(&self.files);
            let (requeued, by_user) = {
                let mut inner = lock(&self.inner);
                inner.running.remove(&key);
                let by_user = inner.user_cancelled.remove(&key);
                (inner.queue.contains(&key), by_user)
            };
            st.stage = None;
            st.finished_at = Some(now());
            // A re-run asked for while this one ended waits in the queue; a
            // run cut short by quitting is picked up again at the next start.
            let stopped = self.stopped.load(Ordering::SeqCst);
            match outcome {
                _ if requeued => st.status = Status::Queued,
                Ok(()) => {}
                Err(_) if stopped => st.status = Status::Queued,
                Err(_) if cancel.is_cancelled() => {
                    st.status = Status::Cancelled;
                    st.cancelled_by_user = by_user;
                }
                Err(e) => {
                    st.status = Status::Failed;
                    st.error = Some(e);
                }
            }
            self.save(env, &st);
        }
        self.pump(deps);
    }

    /// Context, step 1, repository facts, step 2, result. On success `st` is
    /// the final `Done` state and the result file is written; on error the
    /// previous result is untouched.
    fn analyse(
        &self,
        env: &dyn Env,
        st: &mut AnalysisState,
        cancel: &Cancel,
    ) -> Result<(), String> {
        let cfg = env.config();
        let root = config::expand_tilde(cfg.repo_root.as_deref().ok_or(NO_REPO_ROOT)?);
        let key = st.key.clone();
        let ctx = env.context(&key)?;
        let hash = schedule::task_hash(&ctx.summary, &ctx.description);
        let repos = worktree::list_repos(&root);
        let (mcp_json, has_cbm, has_jira) =
            agent::mcp_config_json(&env.claude_json(), &cfg.analysis.jira_mcp_server);
        // Without the graph server in the run the index is of no use to the
        // agent: every repository counts as not indexed.
        let index = if has_cbm { env.index() } else { Vec::new() };
        let history = self.history(&ctx, &repos);
        let checked_cancel = || {
            if cancel.is_cancelled() {
                Err("Cancelled".to_string())
            } else {
                Ok(())
            }
        };
        checked_cancel()?;

        let mcp = agent::write_temp_mcp_config(&mcp_json)
            .map_err(|e| format!("Cannot write the MCP config: {e}"))?;
        let jira_server = has_jira.then_some(cfg.analysis.jira_mcp_server.as_str());
        // Both steps append to the log: it holds this whole run, nothing older.
        let log = self
            .store
            .clear_log(&key)
            .map_err(|e| format!("Cannot write log: {e}"))?;

        self.set_stage(env, st, Stage::Select);
        let with_index: Vec<(Repo, bool)> = repos
            .iter()
            .map(|r| {
                let p = canon(&r.path);
                let indexed = index.iter().any(|i| canon(&i.root_path) == p);
                (r.clone(), indexed)
            })
            .collect();
        let step = Step::Select {
            model: cfg.analysis.select_model.clone(),
            schema: prompt::SELECT_SCHEMA.to_string(),
        };
        let args = agent::claude_args(
            &step,
            cfg.analysis.select_max_turns,
            mcp.path(),
            jira_server,
            &prompt::select_prompt(&ctx, &with_index, &history),
        );
        let timeout = Duration::from_secs(cfg.analysis.select_timeout_min * 60);
        let r = self.step(env, st, &args, &root, timeout, &log, cancel)?;
        if !r.ok {
            return Err(step_error("Repository selection", &r));
        }
        let structured = r
            .structured
            .ok_or("Repository selection returned no answer")?;
        let sel: Selection = prompt::selected_repos(&structured, &repos)?;
        checked_cancel()?;

        let metas: Vec<_> = sel
            .repos
            .iter()
            .filter_map(|(name, _)| repos.iter().find(|r| r.name == *name))
            .map(|r| context::repo_meta(r, &index))
            .collect();
        self.set_stage(env, st, Stage::Deep);
        let step = Step::Deep {
            repos: metas.iter().map(|m| m.name.clone()).collect(),
        };
        let args = agent::claude_args(
            &step,
            cfg.analysis.deep_max_turns,
            mcp.path(),
            jira_server,
            &prompt::deep_prompt(&ctx, &metas, &root, &sel),
        );
        let timeout = Duration::from_secs(cfg.analysis.deep_timeout_min * 60);
        let r = self.step(env, st, &args, &root, timeout, &log, cancel)?;
        if !r.ok {
            return Err(step_error("Analysis", &r));
        }
        let body = r.text.trim();
        if body.is_empty() {
            return Err("The analysis came back empty".into());
        }
        checked_cancel()?;

        let mut done = AnalysisState {
            status: Status::Done,
            task_hash: Some(hash),
            task_updated: st.seen_updated.clone(),
            outdated: false,
            finished_at: Some(now()),
            without_index: metas
                .iter()
                .filter(|m| !m.indexed)
                .map(|m| m.name.clone())
                .collect(),
            repos: metas,
            select_notes: Some(sel.notes).filter(|n| !n.is_empty()),
            error: None,
            ..st.clone()
        };
        let local = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let md = format!("{}\n{body}\n", prompt::header(&key, &done, &local));
        self.store
            .write_result(&key, &md)
            .map_err(|e| format!("Cannot write the result: {e}"))?;
        done.stage = None;
        *st = done;
        Ok(())
    }

    fn history(&self, ctx: &TaskContext, repos: &[Repo]) -> History {
        let mut related: Vec<String> = ctx
            .links
            .iter()
            .map(|l| l.key.clone())
            .chain(ctx.epic.iter().map(|e| e.key.clone()))
            .chain(ctx.epic_siblings.iter().map(|i| i.key.clone()))
            .filter(|k| *k != ctx.key && safe_component(k).is_ok())
            .collect();
        related.sort();
        related.dedup();
        context::history(&self.worktrees_root, repos, &ctx.key, &related)
    }

    fn set_stage(&self, env: &dyn Env, st: &mut AnalysisState, stage: Stage) {
        st.stage = Some(stage);
        let _files = lock(&self.files);
        self.save(env, st);
    }

    /// One `claude` run; turns and tokens add up across both steps, live from
    /// the stream and then exactly from the result.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &self,
        env: &dyn Env,
        st: &mut AnalysisState,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
        log: &Path,
        cancel: &Cancel,
    ) -> Result<RunResult, String> {
        let base = (st.turns, st.tokens_in, st.tokens_out);
        let mut on_event = |ev: &Event| {
            if let Event::Turn {
                tokens_in,
                tokens_out,
            } = ev
            {
                st.turns += 1;
                st.tokens_in += tokens_in;
                st.tokens_out += tokens_out;
                let _files = lock(&self.files);
                self.save(env, st);
            }
        };
        let r = env.run_claude(args, cwd, timeout, log, cancel, &mut on_event)?;
        if r.turns > 0 {
            st.turns = base.0 + r.turns;
        }
        if r.tokens_in + r.tokens_out > 0 {
            st.tokens_in = base.1 + r.tokens_in;
            st.tokens_out = base.2 + r.tokens_out;
        }
        Ok(r)
    }
}

fn step_error(what: &str, r: &RunResult) -> String {
    let text = r.text.trim();
    if text.is_empty() {
        format!("{what} failed: {}", r.subtype)
    } else {
        format!("{what} failed ({}): {text}", r.subtype)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Fake {
        cfg: Mutex<Config>,
        summary: Mutex<String>,
        claude_json: String,
        index: Vec<IndexedProject>,
        select_ok: AtomicBool,
        context_fails: AtomicBool,
        context_calls: AtomicUsize,
        /// While set, every `claude` run waits (until cancelled).
        blocked: AtomicBool,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        calls: Mutex<Vec<(Vec<String>, PathBuf)>>,
        events: Mutex<Vec<AnalysisState>>,
    }

    impl Fake {
        fn new(root: Option<&Path>) -> Arc<Fake> {
            let cfg = Config {
                repo_root: root.map(Path::to_path_buf),
                ..Default::default()
            };
            Arc::new(Fake {
                cfg: Mutex::new(cfg),
                summary: Mutex::new("Add retries".into()),
                claude_json:
                    r#"{"mcpServers":{"atlassian":{"command":"x"},"codebase-memory-mcp":{"command":"y"}}}"#
                        .into(),
                index: root
                    .map(|r| IndexedProject {
                        name: "repos-a".into(),
                        root_path: r.join("a"),
                        branch: None,
                    })
                    .into_iter()
                    .collect(),
                select_ok: AtomicBool::new(true),
                context_fails: AtomicBool::new(false),
                context_calls: AtomicUsize::new(0),
                blocked: AtomicBool::new(false),
                in_flight: AtomicUsize::new(0),
                max_in_flight: AtomicUsize::new(0),
                calls: Mutex::new(Vec::new()),
                events: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> Vec<(Vec<String>, PathBuf)> {
            lock(&self.calls).clone()
        }
    }

    impl Env for Fake {
        fn config(&self) -> Config {
            lock(&self.cfg).clone()
        }

        fn context(&self, key: &str) -> Result<TaskContext, String> {
            self.context_calls.fetch_add(1, Ordering::SeqCst);
            if self.context_fails.load(Ordering::SeqCst) {
                return Err("Jira is down".into());
            }
            Ok(TaskContext {
                key: key.into(),
                summary: lock(&self.summary).clone(),
                description: "Make the client retry".into(),
                issue_type: "Story".into(),
                status: "To Do".into(),
                status_category: "new".into(),
                epic: None,
                links: vec![],
                epic_siblings: vec![],
            })
        }

        fn emit(&self, state: &AnalysisState) {
            lock(&self.events).push(state.clone());
        }

        fn run_claude(
            &self,
            args: &[String],
            cwd: &Path,
            _timeout: Duration,
            log: &Path,
            cancel: &Cancel,
            on_event: &mut dyn FnMut(&Event),
        ) -> Result<RunResult, String> {
            lock(&self.calls).push((args.to_vec(), cwd.to_path_buf()));
            let step = if args.iter().any(|a| a == "--json-schema") {
                "select\n"
            } else {
                "deep\n"
            };
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(log)
                .unwrap();
            std::io::Write::write_all(&mut f, step.as_bytes()).unwrap();
            let n = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(n, Ordering::SeqCst);
            while self.blocked.load(Ordering::SeqCst) && !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            on_event(&Event::Turn {
                tokens_in: 100,
                tokens_out: 10,
            });
            let select = args.iter().any(|a| a == "--json-schema");
            Ok(RunResult {
                ok: !select || self.select_ok.load(Ordering::SeqCst),
                subtype: "success".into(),
                text: if select {
                    String::new()
                } else {
                    "## Affected repositories\n\na\n".into()
                },
                structured: select.then(|| {
                    serde_json::json!({
                        "repos": [{"name": "a", "why": "client"}],
                        "search_terms": ["retry"],
                        "notes": "look at the client"
                    })
                }),
                turns: 2,
                tokens_in: 1000,
                tokens_out: 50,
            })
        }

        fn index(&self) -> Vec<IndexedProject> {
            self.index.clone()
        }

        fn claude_json(&self) -> String {
            self.claude_json.clone()
        }
    }

    struct World {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        runner: Arc<Runner>,
        fake: Arc<Fake>,
    }

    fn world(with_root: bool) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repos");
        for r in ["a", "b"] {
            std::fs::create_dir_all(root.join(r).join(".git")).unwrap();
        }
        let runner = Arc::new(Runner::new(
            Store::new(tmp.path().join("analysis")),
            tmp.path().join("worktrees"),
        ));
        let fake = Fake::new(with_root.then_some(root.as_path()));
        World {
            _tmp: tmp,
            root,
            runner,
            fake,
        }
    }

    impl World {
        fn deps(&self) -> Deps {
            self.fake.clone()
        }
        fn state(&self, key: &str) -> Option<AnalysisState> {
            self.runner.store.load(key)
        }
        fn status(&self, key: &str) -> Option<Status> {
            self.state(key).map(|s| s.status)
        }
        fn start(&self, key: &str) {
            self.runner.enqueue(self.fake.as_ref(), key, false).unwrap();
            self.runner.pump(self.deps());
        }
        fn view(&self, key: &str) -> Result<AnalysisView, String> {
            self.runner.view(key, &self.fake.config())
        }
        fn save(&self, st: AnalysisState) {
            self.runner.store.save(&st).unwrap();
        }
        fn queued(&self) -> Vec<String> {
            let mut q: Vec<_> = lock(&self.runner.inner).queue.iter().cloned().collect();
            q.sort();
            q
        }
        fn idle(&self) -> bool {
            let inner = lock(&self.runner.inner);
            inner.queue.is_empty() && inner.running.is_empty()
        }
    }

    fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn issue(key: &str, category: &str, updated: &str) -> Issue {
        Issue {
            key: key.into(),
            summary: "s".into(),
            status: "x".into(),
            status_category: category.into(),
            issue_type: "Story".into(),
            priority: None,
            updated: updated.into(),
            sprints: vec![],
        }
    }

    fn arg_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let i = args.iter().position(|a| a == flag)?;
        Some(&args[i + 1])
    }

    #[test]
    fn run_one_happy_path_writes_header_and_body() {
        let w = world(true);
        w.start("K-1");
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());

        let md = w.runner.store.read_result("K-1").unwrap();
        assert!(md.starts_with("# K-1 — analysis\n\n- Analysed: "), "{md}");
        assert!(md.contains(" · 4 turns · "), "{md}");
        assert!(md.contains("- a @ "), "{md}");
        assert!(md.contains("code index ✓"), "{md}");
        assert!(md.ends_with("\n\n## Affected repositories\n\na\n"), "{md}");

        let st = w.state("K-1").unwrap();
        assert_eq!(st.stage, None);
        assert_eq!(st.error, None);
        assert_eq!(st.turns, 4);
        assert_eq!((st.tokens_in, st.tokens_out), (2000, 100));
        assert_eq!(
            st.task_hash.as_deref(),
            Some(schedule::task_hash("Add retries", "Make the client retry").as_str())
        );
        assert_eq!(st.repos.len(), 1);
        assert_eq!(st.repos[0].name, "a");
        assert!(st.without_index.is_empty());
        assert_eq!(st.repos[0].index_project.as_deref(), Some("repos-a"));
        assert_eq!(st.select_notes.as_deref(), Some("look at the client"));
        assert!(st.started_at.is_some() && st.finished_at.is_some());

        let calls = w.fake.calls();
        assert_eq!(calls.len(), 2);
        let (select, cwd) = &calls[0];
        assert_eq!(cwd, &w.root);
        assert_eq!(arg_after(select, "--model"), Some("sonnet"));
        assert_eq!(arg_after(select, "--max-turns"), Some("20"));
        let (deep, cwd) = &calls[1];
        assert_eq!(cwd, &w.root);
        assert_eq!(arg_after(deep, "--model"), None);
        assert_eq!(arg_after(deep, "--max-turns"), Some("200"));
        let allowed = arg_after(deep, "--allowedTools").unwrap();
        assert!(allowed.contains("Bash(git -C a log *)"), "{allowed}");
        assert!(!allowed.contains("git -C b "), "{allowed}");
        assert!(
            allowed.contains("mcp__atlassian__jira_get_issue"),
            "{allowed}"
        );
        // The temporary MCP config is gone after the run.
        assert!(!Path::new(arg_after(deep, "--mcp-config").unwrap()).exists());

        let stages: Vec<_> = lock(&w.fake.events)
            .iter()
            .filter(|e| e.status == Status::Running)
            .filter_map(|e| e.stage)
            .collect();
        assert_eq!(stages.first(), Some(&Stage::Context));
        assert!(stages.contains(&Stage::Select) && stages.contains(&Stage::Deep));
    }

    #[test]
    fn without_mcp_servers_no_jira_and_no_index() {
        let mut w = world(true);
        Arc::get_mut(&mut w.fake).unwrap().claude_json = String::new();
        w.start("K-1");
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        for (args, _) in w.fake.calls() {
            assert!(!args.join(" ").contains("atlassian"));
        }
        assert_eq!(w.state("K-1").unwrap().without_index, ["a"]);
        let md = w.runner.store.read_result("K-1").unwrap();
        assert!(
            md.contains("- a @ ") && md.contains("no code index"),
            "{md}"
        );
    }

    #[test]
    fn run_without_repo_root_fails_cleanly() {
        let w = world(false);
        w.start("K-1");
        wait_until("failed", || {
            w.status("K-1") == Some(Status::Failed) && w.idle()
        });
        let st = w.state("K-1").unwrap();
        assert_eq!(st.error.as_deref(), Some(NO_REPO_ROOT));
        assert!(w.fake.calls().is_empty());
        assert_eq!(w.runner.store.read_result("K-1"), None);
        // A failed task is not queued again by the next board.
        w.runner.observe(&[issue("K-1", "new", "u1")], w.deps());
        assert!(w.idle());
        assert_eq!(w.status("K-1"), Some(Status::Failed));
    }

    #[test]
    fn select_failure_keeps_previous_result() {
        let w = world(true);
        w.runner.store.write_result("K-1", "previous").unwrap();
        w.fake.select_ok.store(false, Ordering::SeqCst);
        w.start("K-1");
        wait_until("failed", || {
            w.status("K-1") == Some(Status::Failed) && w.idle()
        });
        assert_eq!(
            w.runner.store.read_result("K-1").as_deref(),
            Some("previous")
        );
        assert_eq!(w.fake.calls().len(), 1);
        assert!(
            w.state("K-1")
                .unwrap()
                .error
                .unwrap()
                .contains("Repository selection")
        );
    }

    #[test]
    fn concurrency_limit_respected() {
        let w = world(true);
        w.fake.blocked.store(true, Ordering::SeqCst);
        for k in ["K-1", "K-2", "K-3"] {
            w.runner.enqueue(w.fake.as_ref(), k, false).unwrap();
        }
        w.runner.pump(w.deps());
        wait_until("two runs", || w.fake.in_flight.load(Ordering::SeqCst) == 2);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(w.fake.in_flight.load(Ordering::SeqCst), 2);
        assert_eq!(w.status("K-3"), Some(Status::Queued));
        assert_eq!(w.view("K-3").unwrap().queue_position, Some(0));
        w.fake.blocked.store(false, Ordering::SeqCst);
        wait_until("all done", || {
            ["K-1", "K-2", "K-3"]
                .iter()
                .all(|k| w.status(k) == Some(Status::Done))
                && w.idle()
        });
        assert_eq!(w.fake.max_in_flight.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn zero_concurrency_still_runs_one() {
        let w = world(true);
        lock(&w.fake.cfg).analysis.concurrency = 0;
        w.start("K-1");
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
    }

    #[test]
    fn rerun_while_running_cancels_and_requeues() {
        let w = world(true);
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.start("K-1");
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.rerun(w.fake.as_ref(), "K-1").unwrap();
        w.runner.pump(w.deps());
        // The cancelled run ends, the re-run starts and waits again.
        wait_until("second run", || {
            w.fake.calls().len() == 2 && w.fake.in_flight.load(Ordering::SeqCst) == 1
        });
        assert!(
            lock(&w.fake.events)
                .iter()
                .all(|e| e.status != Status::Cancelled)
        );
        w.fake.blocked.store(false, Ordering::SeqCst);
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        assert_eq!(w.fake.calls().len(), 3);
    }

    #[test]
    fn cancel_queued_and_running() {
        let w = world(true);
        lock(&w.fake.cfg).analysis.concurrency = 1;
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.start("K-1");
        w.start("K-2");
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.cancel(w.fake.as_ref(), "K-2").unwrap();
        assert_eq!(w.status("K-2"), Some(Status::Cancelled));
        w.runner.cancel(w.fake.as_ref(), "K-1").unwrap();
        wait_until("cancelled", || {
            w.status("K-1") == Some(Status::Cancelled) && w.idle()
        });
        assert_eq!(w.fake.calls().len(), 1);
        for k in ["K-1", "K-2"] {
            assert!(w.state(k).unwrap().cancelled_by_user, "{k}");
        }
        // The user's Cancel is not undone by the board, even after a restart.
        w.fake.blocked.store(false, Ordering::SeqCst);
        w.runner.startup(w.deps());
        let board = [
            issue("K-1", "new", "u1"),
            issue("K-2", "indeterminate", "u2"),
        ];
        w.runner.observe(&board, w.deps());
        w.runner.observe(&board, w.deps());
        assert!(w.idle());
        assert_eq!(w.fake.calls().len(), 1);
        assert!(!w.state("K-2").unwrap().outdated);
        assert!(w.runner.cancel(w.fake.as_ref(), "../x").is_err());
        assert!(w.runner.enqueue(w.fake.as_ref(), "a/b", true).is_err());
    }

    #[test]
    fn observe_enqueues_new_not_done() {
        let w = world(true);
        w.fake.blocked.store(true, Ordering::SeqCst);
        let board = [
            issue("K-1", "new", "u"),
            issue("K-2", "indeterminate", "u"),
            issue("K-3", "done", "u"),
            issue("../K-4", "new", "u"),
        ];
        w.runner.observe(&board, w.deps());
        assert!(w.state("K-1").is_some());
        assert!(w.state("K-2").is_some());
        assert_eq!(w.state("K-3"), None);
        assert!(w.runner.store.load_all().len() == 2);
        // Already queued or running: a second board adds nothing.
        w.runner.observe(&board, w.deps());
        let inner = lock(&w.runner.inner);
        assert_eq!(inner.queue.len() + inner.running.len(), 2);
        drop(inner);
        w.runner.shutdown();
    }

    #[test]
    fn observe_does_nothing_when_disabled() {
        let w = world(true);
        lock(&w.fake.cfg).analysis.enabled = false;
        w.runner.observe(&[issue("K-1", "new", "u")], w.deps());
        assert_eq!(w.state("K-1"), None);
        // A manual run still works.
        w.runner.rerun(w.fake.as_ref(), "K-1").unwrap();
        w.runner.pump(w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
    }

    #[test]
    fn observe_cancels_tasks_left_board() {
        let w = world(true);
        lock(&w.fake.cfg).analysis.concurrency = 1;
        w.fake.blocked.store(true, Ordering::SeqCst);
        let board = [issue("K-1", "new", "u"), issue("K-2", "new", "u")];
        w.runner.observe(&board, w.deps());
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.observe(&[], w.deps());
        wait_until("cancelled", || {
            w.status("K-1") == Some(Status::Cancelled)
                && w.status("K-2") == Some(Status::Cancelled)
                && w.idle()
        });
        assert_eq!(w.fake.calls().len(), 1);
        for k in ["K-1", "K-2"] {
            assert!(!w.state(k).unwrap().cancelled_by_user, "{k}");
        }
        // Back on the board with a change: analysed after all.
        w.fake.blocked.store(false, Ordering::SeqCst);
        w.runner.observe(&[issue("K-1", "new", "u2")], w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        assert_eq!(w.status("K-2"), Some(Status::Cancelled));
    }

    #[test]
    fn startup_requeues_unfinished() {
        let w = world(true);
        lock(&w.fake.cfg).analysis.enabled = false;
        for (k, s) in [
            ("K-1", Status::Running),
            ("K-2", Status::Queued),
            ("K-3", Status::Done),
            ("K-4", Status::Failed),
        ] {
            w.runner
                .store
                .save(&AnalysisState {
                    key: k.into(),
                    status: s,
                    ..Default::default()
                })
                .unwrap();
        }
        w.runner.startup(w.deps());
        assert_eq!(w.queued(), ["K-1", "K-2"]);
        assert_eq!(w.status("K-1"), Some(Status::Queued));
        assert_eq!(w.status("K-3"), Some(Status::Done));
        assert_eq!(w.status("K-4"), Some(Status::Failed));
        // Automatic analysis is off: restored runs wait, even across boards.
        let board = [issue("K-1", "new", "u"), issue("K-2", "new", "u")];
        w.runner.observe(&board, w.deps());
        std::thread::sleep(Duration::from_millis(50));
        assert!(w.fake.calls().is_empty());
        assert_eq!(w.queued(), ["K-1", "K-2"]);
        // A manual run still starts.
        w.runner.rerun(w.fake.as_ref(), "K-9").unwrap();
        w.runner.pump(w.deps());
        wait_until("manual run", || w.status("K-9") == Some(Status::Done));
        w.runner.shutdown();
    }

    #[test]
    fn startup_starts_restored_runs_only_with_auto_and_root() {
        let w = world(false);
        let queued = |k: &str| AnalysisState {
            key: k.into(),
            ..Default::default()
        };
        w.save(queued("K-1"));
        w.runner.startup(w.deps());
        std::thread::sleep(Duration::from_millis(50));
        assert!(lock(&w.runner.inner).running.is_empty());
        assert_eq!(w.status("K-1"), Some(Status::Queued));

        let w = world(true);
        w.save(queued("K-1"));
        w.runner.startup(w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
    }

    #[test]
    fn failing_task_not_requeued_every_poll() {
        let w = world(true);
        w.fake.select_ok.store(false, Ordering::SeqCst);
        let board = [issue("K-1", "new", "u1")];
        w.runner.observe(&board, w.deps());
        wait_until("failed", || {
            w.status("K-1") == Some(Status::Failed) && w.idle()
        });
        for _ in 0..3 {
            w.runner.observe(&board, w.deps());
        }
        assert!(w.idle());
        assert_eq!(w.fake.calls().len(), 1);
        // The task changed: one more try, in any status category.
        w.runner
            .observe(&[issue("K-1", "indeterminate", "u2")], w.deps());
        wait_until("retried", || {
            w.fake.calls().len() == 2 && w.status("K-1") == Some(Status::Failed) && w.idle()
        });
        assert!(!w.state("K-1").unwrap().outdated);
    }

    #[test]
    fn startup_retries_runs_without_result_once() {
        let w = world(true);
        w.fake.select_ok.store(false, Ordering::SeqCst);
        let ended = |k: &str, status, by_user, hash: Option<&str>| AnalysisState {
            key: k.into(),
            status,
            cancelled_by_user: by_user,
            task_hash: hash.map(String::from),
            seen_updated: Some("u1".into()),
            ..Default::default()
        };
        w.save(ended("K-1", Status::Failed, false, None));
        w.save(ended("K-2", Status::Cancelled, true, None));
        w.save(ended("K-3", Status::Cancelled, false, None));
        w.save(ended("K-4", Status::Failed, false, None));
        w.save(ended("K-5", Status::Failed, false, Some("h")));
        w.save(ended("K-6", Status::Failed, false, None));
        w.runner.startup(w.deps());
        assert!(w.idle());
        let board = [
            issue("K-1", "new", "u1"),
            issue("K-2", "new", "u1"),
            issue("K-3", "indeterminate", "u1"),
            issue("K-4", "done", "u1"),
            issue("K-5", "new", "u1"),
        ];
        w.runner.observe(&board, w.deps());
        wait_until("retried", || {
            ["K-1", "K-3"]
                .iter()
                .all(|k| w.status(k) == Some(Status::Failed))
                && w.idle()
        });
        assert_eq!(w.fake.calls().len(), 2);
        assert_eq!(w.status("K-2"), Some(Status::Cancelled));
        // Once per start: neither the next board nor K-6 joining it later.
        let mut board = board.to_vec();
        board.push(issue("K-6", "new", "u1"));
        w.runner.observe(&board, w.deps());
        assert!(w.idle());
        assert_eq!(w.fake.calls().len(), 2);
    }

    #[test]
    fn failed_context_lookup_backs_off() {
        let w = world(true);
        w.save(AnalysisState {
            key: "K-1".into(),
            status: Status::Done,
            task_hash: Some("old".into()),
            seen_updated: Some("u1".into()),
            ..Default::default()
        });
        w.fake.context_fails.store(true, Ordering::SeqCst);
        let board = [issue("K-1", "indeterminate", "u2")];
        w.runner.observe(&board, w.deps());
        w.runner.observe(&board, w.deps());
        assert_eq!(w.fake.context_calls.load(Ordering::SeqCst), 1);
        assert_eq!(w.state("K-1").unwrap().seen_updated.as_deref(), Some("u1"));
        // Five minutes later it is asked again.
        w.fake.context_fails.store(false, Ordering::SeqCst);
        let past = Instant::now().checked_sub(CONTEXT_BACKOFF).unwrap();
        lock(&w.runner.inner)
            .context_failed
            .insert("K-1".into(), past);
        w.runner.observe(&board, w.deps());
        assert_eq!(w.fake.context_calls.load(Ordering::SeqCst), 2);
        let st = w.state("K-1").unwrap();
        assert!(st.outdated);
        assert_eq!(st.seen_updated.as_deref(), Some("u2"));
        assert!(lock(&w.runner.inner).context_failed.is_empty());
    }

    #[test]
    fn view_reports_root_and_auto() {
        let w = world(false);
        lock(&w.fake.cfg).analysis.enabled = false;
        let v = w.view("K-1").unwrap();
        assert!(!v.repo_root_set && !v.auto_enabled);
        let w = world(true);
        let v = w.view("K-1").unwrap();
        assert!(v.repo_root_set && v.auto_enabled);
    }

    #[test]
    fn shutdown_cancels_runs_and_leaves_them_queued() {
        let w = world(true);
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.start("K-1");
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.shutdown();
        assert!(lock(&w.runner.inner).running.is_empty());
        assert_eq!(w.fake.in_flight.load(Ordering::SeqCst), 0);
        assert_eq!(w.status("K-1"), Some(Status::Queued));
        // Nothing starts after shutdown.
        w.start("K-2");
        assert_eq!(w.fake.calls().len(), 1);
    }

    #[test]
    fn outdated_in_progress_not_requeued() {
        let w = world(true);
        w.runner
            .store
            .save(&AnalysisState {
                key: "K-1".into(),
                status: Status::Done,
                task_hash: Some("old".into()),
                seen_updated: Some("u1".into()),
                ..Default::default()
            })
            .unwrap();
        w.runner
            .observe(&[issue("K-1", "indeterminate", "u2")], w.deps());
        let st = w.state("K-1").unwrap();
        assert!(st.outdated);
        assert_eq!(st.status, Status::Done);
        assert_eq!(st.seen_updated.as_deref(), Some("u2"));
        assert!(w.idle());
        assert!(w.fake.calls().is_empty());
        assert!(w.runner.summaries()["K-1"].outdated);
    }

    #[test]
    fn todo_change_reruns_after_debounce() {
        let w = world(true);
        w.runner
            .store
            .save(&AnalysisState {
                key: "K-1".into(),
                status: Status::Done,
                task_hash: Some("old".into()),
                seen_updated: Some("u1".into()),
                ..Default::default()
            })
            .unwrap();
        w.runner.observe(&[issue("K-1", "new", "u2")], w.deps());
        assert!(w.idle());
        let mut st = w.state("K-1").unwrap();
        assert!(st.pending_since.is_some());
        st.pending_since = Some(now() - 601);
        w.runner.store.save(&st).unwrap();
        w.runner.observe(&[issue("K-1", "new", "u2")], w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        let st = w.state("K-1").unwrap();
        assert_eq!(st.pending_since, None);
        assert_ne!(st.task_hash.as_deref(), Some("old"));
    }

    #[test]
    fn view_renders_result() {
        let w = world(true);
        w.runner.store.write_result("K-1", "# Title").unwrap();
        let v = w.view("K-1").unwrap();
        assert_eq!(v.html.as_deref(), Some("<h1>Title</h1>\n"));
        assert_eq!(v.state, None);
        assert_eq!(v.queue_position, None);
        assert!(w.view("..").is_err());
    }

    #[test]
    fn observe_without_root_writes_nothing_then_queues_after_root_set() {
        let w = world(false);
        let board = [
            issue("K-1", "new", "u1"),
            issue("K-2", "indeterminate", "u1"),
        ];
        w.runner.observe(&board, w.deps());
        assert!(w.runner.store.load_all().is_empty());
        assert!(w.idle());
        lock(&w.fake.cfg).repo_root = Some(w.root.clone());
        w.runner.observe(&board, w.deps());
        wait_until("done", || {
            w.status("K-1") == Some(Status::Done)
                && w.status("K-2") == Some(Status::Done)
                && w.idle()
        });
    }

    #[test]
    fn observe_due_while_running_does_not_queue_duplicate() {
        let w = world(true);
        w.runner
            .store
            .save(&AnalysisState {
                key: "K-1".into(),
                status: Status::Done,
                seen_updated: Some("u1".into()),
                pending_hash: Some("h".into()),
                pending_since: Some(0),
                ..Default::default()
            })
            .unwrap();
        // Popped by `pump`, its run not yet marked `Running` on disk.
        lock(&w.runner.inner)
            .running
            .insert("K-1".into(), Cancel::default());
        w.runner.observe(&[issue("K-1", "new", "u1")], w.deps());
        assert!(lock(&w.runner.inner).queue.is_empty());
        assert_eq!(w.status("K-1"), Some(Status::Done));
        // A manual re-run may still wait behind it.
        w.runner.rerun(w.fake.as_ref(), "K-1").unwrap();
        assert_eq!(lock(&w.runner.inner).queue.len(), 1);
    }

    #[test]
    fn new_task_run_records_board_updated() {
        let w = world(true);
        w.runner
            .observe(&[issue("K-1", "new", "2026-12-17T10:00")], w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        let st = w.state("K-1").unwrap();
        assert_eq!(st.task_updated.as_deref(), Some("2026-12-17T10:00"));
        assert_eq!(st.seen_updated.as_deref(), Some("2026-12-17T10:00"));
    }

    #[test]
    fn log_holds_the_whole_last_run() {
        let w = world(true);
        let log = w.runner.store.log_path("K-1");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, "older run\n").unwrap();
        w.start("K-1");
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text, "select\ndeep\n");
    }

    #[test]
    fn observe_recovers_from_poisoned_lock() {
        let w = world(true);
        let r = w.runner.clone();
        let _ = std::thread::spawn(move || {
            let _g = r.observing.lock().unwrap();
            panic!("poison");
        })
        .join();
        w.runner.observe(&[issue("K-1", "new", "u")], w.deps());
        assert!(w.state("K-1").is_some());
        w.runner.shutdown();
    }

    #[test]
    fn pump_after_shutdown_starts_nothing() {
        let w = world(true);
        w.runner.enqueue(w.fake.as_ref(), "K-1", false).unwrap();
        w.runner.shutdown();
        w.runner.pump(w.deps());
        assert!(lock(&w.runner.inner).running.is_empty());
        assert!(w.fake.calls().is_empty());
    }
}
