//! The analysis queue: which tasks wait, which run, and one run from Jira
//! context to the result file.
//!
//! Locks, always taken in this order and never held across a `claude` run or
//! a Jira call (the one exception is the `observing` guard, see below):
//! 1. the store's state lock — every read-modify-write of a `<KEY>.json`
//!    (`Store::update`) and the emit that reports it, so events leave in the
//!    order the states were saved;
//! 2. `inner` — the queue and the running set.
//!
//! `observing` is a `try_lock` re-entrancy guard held across `observe`'s
//! per-task `summary_description` Jira calls; nothing ever blocks on it (a
//! concurrent `observe` is skipped).
//!
//! A running task's state file is written only by its run: `update_idle`
//! (enqueue, cancel) leaves it to the run's finish, and observe leaves any
//! `Queued`/`Running` state alone. The one exception is `cancelled_by_user`:
//! the user's Cancel sets it at once (and a later Run clears it), so a quit
//! before the run ends does not undo the Cancel at the next start.

use super::agent::{self, Cancel, CancelReason, Event, RunResult, Step};
use super::context::{self, History};
use super::prompt::{self, Selection};
use super::render;
use super::schedule::{self, Seen};
use super::store::{AnalysisState, Stage, Status, Store};
use crate::code_index::IndexedProject;
use crate::commands::safe_component;
use crate::config::{self, Config, lock};
use crate::jira::{Issue, TaskContext};
use crate::worktree::{self, Repo};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ts_rs::TS;

const NO_REPO_ROOT: &str = "Choose a repository root in Settings to analyse tasks";
/// How long `shutdown` waits for the runs to kill their process groups.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// What a run takes from the outside world; faked in tests.
pub trait Env: Send + Sync {
    fn config(&self) -> Config;
    /// Everything a run needs from Jira.
    fn context(&self, key: &str) -> Result<TaskContext, String>;
    /// The task's summary and description: what `schedule::task_hash` covers.
    fn summary_description(&self, key: &str) -> Result<(String, String), String>;
    fn emit(&self, state: &AnalysisState);
    /// The queue changed: queued tasks may have moved.
    fn queue_changed(&self);
    /// A run has ended `Done`, and its state and result are saved.
    fn finished(&self, key: &str);
    fn run_claude(
        &self,
        call: &ClaudeCall,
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

/// One `claude` run as the runner asks for it; the `Env` adds the binary
/// and the user's environment.
pub struct ClaudeCall<'a> {
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub timeout: Duration,
    pub log: &'a Path,
}

/// What `observe` needs of a board task.
#[derive(Clone, Debug)]
pub struct BoardTask {
    pub key: String,
    pub status_category: String,
    pub updated: String,
}

impl From<&Issue> for BoardTask {
    fn from(i: &Issue) -> Self {
        BoardTask {
            key: i.key.clone(),
            status_category: i.status_category.clone(),
            updated: i.updated.clone(),
        }
    }
}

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

/// A queued task and who asked for it.
struct Entry {
    key: String,
    /// The user's Run: starts even with automatic analysis off.
    manual: bool,
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<Entry>,
    /// A cancelled run stays here until it has finished; meanwhile the same
    /// key may wait in `queue` (re-run) but is not started twice.
    running: HashMap<String, Cancel>,
    /// Retryable tasks (`schedule::retryable`) found at startup; the first
    /// board that has them gives them one more try.
    retry_at_start: HashSet<String>,
}

/// What `update_idle` does to a running task's `cancelled_by_user`.
#[derive(Clone, Copy)]
enum WhileRunning {
    Leave,
    SetCancelledByUser(bool),
}

pub struct Runner {
    store: Store,
    worktrees_root: PathBuf,
    inner: Mutex<Inner>,
    /// Held by the one `observe` in progress, Jira calls included; another
    /// one is skipped, nothing waits for it.
    observing: Mutex<()>,
    stopped: AtomicBool,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Runs start on their own (board changes, app start) only with this.
fn auto(cfg: &Config) -> bool {
    cfg.analysis.enabled && cfg.repo_root.is_some()
}

fn queue_pos(queue: &VecDeque<Entry>, key: &str) -> Option<usize> {
    queue.iter().position(|e| e.key == key)
}

/// Puts `key` in the queue once; a manual entry goes to the head (an
/// automatic one already there becomes manual), an automatic one to the
/// tail. Returns whether the order changed.
fn queue_put(queue: &mut VecDeque<Entry>, key: &str, manual: bool) -> bool {
    let pos = queue_pos(queue, key);
    if manual {
        if let Some(i) = pos {
            queue.remove(i);
        }
        let key = key.to_string();
        queue.push_front(Entry { key, manual });
        pos != Some(0)
    } else if pos.is_none() {
        let key = key.to_string();
        queue.push_back(Entry { key, manual });
        true
    } else {
        false
    }
}

/// How a run ends. A re-run asked for meanwhile waits in the queue; a run
/// cut short by quitting is picked up again at the next start.
fn finish(
    st: &mut AnalysisState,
    outcome: Result<(), String>,
    requeued: bool,
    cancelled: Option<CancelReason>,
) {
    st.stage = None;
    st.finished_at = Some(now());
    if requeued {
        st.status = Status::Queued;
        return;
    }
    let Err(e) = outcome else {
        return;
    };
    match cancelled {
        Some(CancelReason::Shutdown) => st.status = Status::Queued,
        Some(reason) => {
            st.status = Status::Cancelled;
            st.cancelled_by_user = reason == CancelReason::User;
        }
        None => {
            st.status = Status::Failed;
            st.error = Some(e);
        }
    }
}

impl Runner {
    pub fn new(store: Store, worktrees_root: PathBuf) -> Self {
        Runner {
            store,
            worktrees_root,
            inner: Mutex::new(Inner::default()),
            observing: Mutex::new(()),
            stopped: AtomicBool::new(false),
        }
    }

    /// The analysis files store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// `Store::update` that reports the saved state.
    fn update(
        &self,
        env: &dyn Env,
        key: &str,
        f: impl FnOnce(&mut Option<AnalysisState>) -> bool,
    ) -> Option<AnalysisState> {
        self.store.update(key, f, |st| env.emit(st))
    }

    /// One step against a run's start and finish: `queue` edits the queue
    /// (told whether `key` runs) and returns whether it changed it; then,
    /// unless `key` runs, `write` may change its state (told whether the
    /// queue changed). A running task's state is left to its run's finish,
    /// but for `cancelled_by_user`, set as `while_running` says.
    fn update_idle(
        &self,
        env: &dyn Env,
        key: &str,
        queue: impl FnOnce(&mut Inner, bool) -> bool,
        write: impl FnOnce(&mut Option<AnalysisState>, bool) -> bool,
        while_running: WhileRunning,
    ) {
        let mut moved = false;
        self.update(env, key, |slot| {
            let running = {
                let mut inner = lock(&self.inner);
                let running = inner.running.contains_key(key);
                moved = queue(&mut inner, running);
                running
            };
            if !running {
                return write(slot, moved);
            }
            match (slot.as_mut(), while_running) {
                (Some(st), WhileRunning::SetCancelledByUser(by_user))
                    if st.cancelled_by_user != by_user =>
                {
                    st.cancelled_by_user = by_user;
                    true
                }
                _ => false,
            }
        });
        if moved {
            env.queue_changed();
        }
    }

    /// The run's own writes of its `Running` state; `cancelled_by_user`
    /// stays as `update_idle` left it.
    fn save_run(&self, env: &dyn Env, st: &AnalysisState) {
        self.update(env, &st.key, |slot| {
            let by_user = slot.as_ref().is_some_and(|s| s.cancelled_by_user);
            *slot = Some(AnalysisState {
                cancelled_by_user: by_user,
                ..st.clone()
            });
            true
        });
    }

    /// Puts `key` in the queue once and marks it `Queued`; the previous
    /// result's repositories and metrics stay until the run starts.
    /// A `manual` entry (the user's Run) goes first and starts even with
    /// automatic analysis off; it may wait behind a run of the same key,
    /// whose finish then writes the state. An automatic entry goes last and
    /// is dropped while the key runs.
    pub fn enqueue(&self, env: &dyn Env, key: &str, manual: bool) -> Result<(), String> {
        self.enqueue_seen(env, key, manual, None)
    }

    /// `enqueue`, also recording the board's `updated` the run will answer.
    fn enqueue_seen(
        &self,
        env: &dyn Env,
        key: &str,
        manual: bool,
        seen_updated: Option<&str>,
    ) -> Result<(), String> {
        safe_component(key)?;
        self.update_idle(
            env,
            key,
            |inner, running| (manual || !running) && queue_put(&mut inner.queue, key, manual),
            |slot, _| {
                // A new task has no state yet: the default status is `Queued`
                // too, but the file must exist for the UI and the next start.
                let seen = slot.as_ref().and_then(|s| s.seen_updated.as_deref());
                let seen_changes = seen_updated.is_some_and(|u| seen != Some(u));
                if !seen_changes && slot.as_ref().is_some_and(|s| s.status == Status::Queued) {
                    return false;
                }
                let st = slot.get_or_insert_with(|| AnalysisState::new(key));
                st.mark_queued();
                if let Some(u) = seen_updated {
                    st.seen_updated = Some(u.to_string());
                }
                true
            },
            if manual {
                WhileRunning::SetCancelledByUser(false)
            } else {
                WhileRunning::Leave
            },
        );
        Ok(())
    }

    /// The user's Cancel: takes `key` out of the queue and cancels its run,
    /// if any. Only a manual run starts it again: neither the board's retry
    /// (`schedule::retryable`), nor a To Do edit (`schedule::on_hash`, `due`),
    /// nor the next start, even when the quit did not wait for the run.
    pub fn cancel(&self, env: &dyn Env, key: &str) -> Result<(), String> {
        self.cancel_as(env, key, CancelReason::User)
    }

    fn cancel_as(&self, env: &dyn Env, key: &str, reason: CancelReason) -> Result<(), String> {
        safe_component(key)?;
        self.update_idle(
            env,
            key,
            |inner, _| {
                if let Some(c) = inner.running.get(key) {
                    c.cancel(reason);
                }
                let before = inner.queue.len();
                inner.queue.retain(|e| e.key != key);
                inner.queue.len() != before
            },
            |slot, dequeued| {
                if !dequeued {
                    return false;
                }
                let st = slot.get_or_insert_with(|| AnalysisState::new(key));
                st.status = Status::Cancelled;
                st.cancelled_by_user = reason == CancelReason::User;
                st.stage = None;
                true
            },
            if reason == CancelReason::User {
                WhileRunning::SetCancelledByUser(true)
            } else {
                WhileRunning::Leave
            },
        );
        Ok(())
    }

    /// Manual run: cancels a run in progress and puts the task first.
    pub fn rerun(&self, env: &dyn Env, key: &str) -> Result<(), String> {
        safe_component(key)?;
        if let Some(c) = lock(&self.inner).running.get(key) {
            c.cancel(CancelReason::Rerun);
        }
        self.enqueue(env, key, true)
    }

    /// `rerun`, then start what may start.
    pub fn run_now(self: &Arc<Self>, deps: Deps, key: &str) -> Result<(), String> {
        self.rerun(deps.as_ref(), key)?;
        self.pump(deps);
        Ok(())
    }

    /// Cancels every queued or running task not in `keys`.
    pub fn retain(&self, env: &dyn Env, keys: &HashSet<&str>) {
        let gone: HashSet<String> = {
            let inner = lock(&self.inner);
            inner
                .queue
                .iter()
                .map(|e| &e.key)
                .chain(inner.running.keys())
                .filter(|k| !keys.contains(k.as_str()))
                .cloned()
                .collect()
        };
        for k in gone {
            let _ = self.cancel_as(env, &k, CancelReason::Board);
        }
    }

    /// Starts queued tasks while fewer than `concurrency` run: manual ones
    /// always, automatic ones only with automatic analysis on.
    pub fn pump(self: &Arc<Self>, deps: Deps) {
        let cfg = deps.config();
        let limit = cfg.analysis.concurrency.max(1) as usize;
        let auto = auto(&cfg);
        let mut started = false;
        {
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
                    .position(|e| (e.manual || auto) && !inner.running.contains_key(&e.key))
                else {
                    break;
                };
                let Some(Entry { key, .. }) = inner.queue.remove(i) else {
                    break;
                };
                let cancel = Cancel::default();
                inner.running.insert(key.clone(), cancel.clone());
                let (runner, deps) = (self.clone(), deps.clone());
                std::thread::spawn(move || runner.run_one(deps, key, cancel));
                started = true;
            }
        }
        if started {
            deps.queue_changed();
        }
    }

    /// Queues again, as automatic entries, what was queued or running when
    /// the app last quit: it starts when automatic analysis is on (else it
    /// waits, `Queued`, even behind a manual run). Runs that ended without a
    /// result get one more try at the first board.
    pub fn startup(self: &Arc<Self>, deps: Deps) {
        for st in self.store.load_all() {
            if st.is_active() && st.cancelled_by_user {
                // The user's Cancel of a run the quit did not wait for.
                self.update(deps.as_ref(), &st.key, |slot| {
                    let Some(st) = slot else { return false };
                    st.status = Status::Cancelled;
                    st.stage = None;
                    true
                });
            } else if st.is_active() {
                let _ = self.enqueue(deps.as_ref(), &st.key, false);
            } else if schedule::retryable(&st) {
                lock(&self.inner).retry_at_start.insert(st.key);
            }
        }
        self.pump(deps);
    }

    /// Stops starting runs, cancels the running ones and waits a little for
    /// them to kill their process groups. Runs nobody else cancelled are left
    /// `Queued`; runs the user or the board cancelled end `Cancelled`
    /// (`CancelReason` precedence: Shutdown < Rerun < Board < User).
    pub fn shutdown(&self) {
        {
            let inner = lock(&self.inner);
            self.stopped.store(true, Ordering::SeqCst);
            for c in inner.running.values() {
                c.cancel(CancelReason::Shutdown);
            }
        }
        let until = Instant::now() + SHUTDOWN_WAIT;
        while !lock(&self.inner).running.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Reacts to a fresh board: new tasks, edited tasks, tasks that left it.
    /// One at a time; a concurrent call returns at once.
    pub fn observe(self: &Arc<Self>, tasks: &[BoardTask], deps: Deps) {
        let Some(_one) = config::try_lock(&self.observing) else {
            return;
        };
        let cfg = deps.config();
        let env = deps.as_ref();
        let keys: HashSet<&str> = tasks.iter().map(|t| t.key.as_str()).collect();
        self.retain(env, &keys);
        // Without a repository root every run would fail and leave a state
        // that keeps the task from being analysed once the root is set.
        if auto(&cfg) {
            let t = now();
            for task in tasks.iter().filter(|t| safe_component(&t.key).is_ok()) {
                self.observe_one(env, task, t, cfg.analysis.debounce_min);
            }
            // Retries at start are for tasks on the first board only.
            lock(&self.inner).retry_at_start.clear();
            self.pump(deps);
        }
    }

    fn observe_one(&self, env: &dyn Env, task: &BoardTask, now: i64, debounce_min: u64) {
        let key = &task.key;
        let first_since_start = lock(&self.inner).retry_at_start.remove(key);
        let state = self.store.load(key);
        let seen = schedule::on_board(
            state.as_ref(),
            &task.status_category,
            &task.updated,
            first_since_start,
        );
        let state = match seen {
            Seen::Nothing => state,
            Seen::Enqueue => {
                let _ = self.enqueue_seen(env, key, false, Some(&task.updated));
                return;
            }
            Seen::NeedHash => {
                let Ok((summary, description)) = env.summary_description(key) else {
                    return;
                };
                let hash = schedule::task_hash(&summary, &description);
                // Re-read under the lock: a run may have started during the Jira call.
                self.update(env, key, |slot| {
                    let Some(st) = slot.as_mut().filter(|s| !s.is_active()) else {
                        return false;
                    };
                    schedule::on_hash(st, &task.status_category, &task.updated, &hash, now);
                    true
                })
            }
        };
        if state.is_some_and(|s| schedule::due(&s, now, debounce_min)) {
            let _ = self.enqueue(env, key, false);
        }
    }

    /// Summaries of `keys` that have a state.
    pub fn summaries(&self, keys: &[String]) -> HashMap<String, AnalysisSummary> {
        keys.iter()
            .filter(|k| safe_component(k).is_ok())
            .filter_map(|k| {
                let s = self.store.load(k)?;
                let summary = AnalysisSummary {
                    status: s.status,
                    outdated: s.outdated,
                    has_result: self.store.has_result(k),
                };
                Some((k.clone(), summary))
            })
            .collect()
    }

    /// The stored state alone, without rendering the result.
    pub fn state(&self, key: &str) -> Result<Option<AnalysisState>, String> {
        safe_component(key)?;
        Ok(self.store.load(key))
    }

    pub fn view(&self, key: &str, cfg: &Config) -> Result<AnalysisView, String> {
        safe_component(key)?;
        let queue_position = queue_pos(&lock(&self.inner).queue, key).map(|i| i as u32);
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
        let mut st = self
            .update(env, &key, |slot| {
                let st = slot.get_or_insert_with(|| AnalysisState::new(&key));
                st.begin_run(now());
                // Cancelled between `pump` and here.
                st.cancelled_by_user = cancel.reason() == Some(CancelReason::User);
                true
            })
            .unwrap_or_else(|| AnalysisState::new(&key));
        let outcome = self.analyse(env, &mut st, &cancel);
        let ended = self.update(env, &key, |slot| {
            let requeued = {
                let mut inner = lock(&self.inner);
                inner.running.remove(&key);
                queue_pos(&inner.queue, &key).is_some()
            };
            finish(&mut st, outcome, requeued, cancel.reason());
            *slot = Some(st);
            true
        });
        if ended.is_some_and(|st| st.status == Status::Done) {
            env.finished(&key);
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
        // Both wait on subprocesses; neither needs the other.
        let (index, history) = std::thread::scope(|scope| {
            // Without the graph server in the run the index is of no use to
            // the agent: every repository counts as not indexed.
            let index = scope.spawn(|| {
                if has_cbm {
                    context::index_by_path(env.index())
                } else {
                    context::Index::new()
                }
            });
            let history = self.history(&ctx, &repos);
            (index.join().unwrap(), history)
        });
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
            .map(|r| (r.clone(), context::index_project(r, &index).is_some()))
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
        let call = ClaudeCall {
            args: &args,
            cwd: &root,
            timeout: Duration::from_secs(cfg.analysis.select_timeout_min * 60),
            log: &log,
        };
        let r = self.step(env, st, &call, cancel)?;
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
            .filter_map(|(name, why)| {
                let r = repos.iter().find(|r| r.name == *name)?;
                Some(context::repo_meta(r, &index, why))
            })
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
        let call = ClaudeCall {
            args: &args,
            cwd: &root,
            timeout: Duration::from_secs(cfg.analysis.deep_timeout_min * 60),
            log: &log,
        };
        let r = self.step(env, st, &call, cancel)?;
        if !r.ok {
            return Err(step_error("Analysis", &r));
        }
        let body = r.text.trim();
        if body.is_empty() {
            return Err("The analysis came back empty".into());
        }
        checked_cancel()?;

        // Built aside: if the result cannot be written, `st` keeps the
        // previous analysis's hash and repositories.
        let done = AnalysisState {
            status: Status::Done,
            stage: None,
            task_hash: Some(hash),
            outdated: false,
            finished_at: Some(now()),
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
        self.save_run(env, st);
    }

    /// One `claude` run; turns and tokens add up across both steps, live from
    /// the stream and then exactly from the result.
    fn step(
        &self,
        env: &dyn Env,
        st: &mut AnalysisState,
        call: &ClaudeCall,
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
                self.save_run(env, st);
            }
        };
        let r = env.run_claude(call, cancel, &mut on_event)?;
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
        /// While set, a blocked run does not stop when cancelled.
        deaf: AtomicBool,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        calls: Mutex<Vec<(Vec<String>, PathBuf)>>,
        events: Mutex<Vec<AnalysisState>>,
        queue_events: AtomicUsize,
        finished: Mutex<Vec<String>>,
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
                deaf: AtomicBool::new(false),
                in_flight: AtomicUsize::new(0),
                max_in_flight: AtomicUsize::new(0),
                calls: Mutex::new(Vec::new()),
                events: Mutex::new(Vec::new()),
                queue_events: AtomicUsize::new(0),
                finished: Mutex::default(),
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

        fn summary_description(&self, key: &str) -> Result<(String, String), String> {
            let c = self.context(key)?;
            Ok((c.summary, c.description))
        }

        fn emit(&self, state: &AnalysisState) {
            lock(&self.events).push(state.clone());
        }

        fn queue_changed(&self) {
            self.queue_events.fetch_add(1, Ordering::SeqCst);
        }

        fn finished(&self, key: &str) {
            lock(&self.finished).push(key.into());
        }

        fn run_claude(
            &self,
            call: &ClaudeCall,
            cancel: &Cancel,
            on_event: &mut dyn FnMut(&Event),
        ) -> Result<RunResult, String> {
            let (args, log) = (call.args, call.log);
            lock(&self.calls).push((args.to_vec(), call.cwd.to_path_buf()));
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
            while self.blocked.load(Ordering::SeqCst)
                && (self.deaf.load(Ordering::SeqCst) || !cancel.is_cancelled())
            {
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
            let inner = lock(&self.runner.inner);
            let mut q: Vec<_> = inner.queue.iter().map(|e| e.key.clone()).collect();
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

    fn issue(key: &str, category: &str, updated: &str) -> BoardTask {
        BoardTask {
            key: key.into(),
            status_category: category.into(),
            updated: updated.into(),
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
        assert!(st.repos[0].indexed);
        assert_eq!(st.repos[0].index_project.as_deref(), Some("repos-a"));
        assert_eq!(st.repos[0].why.as_deref(), Some("client"));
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
    fn finished_is_told_once_per_successful_run() {
        let w = world(true);
        let run = |key: &str, status: Status| {
            w.start(key);
            wait_until("the end", || w.status(key) == Some(status) && w.idle());
        };
        run("K-1", Status::Done);
        // A later save of the state is not a run.
        let st = w.state("K-1").unwrap();
        w.runner.save_run(w.fake.as_ref(), &st);
        run("K-1", Status::Done);
        w.fake.select_ok.store(false, Ordering::SeqCst);
        run("K-2", Status::Failed);
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.start("K-3");
        wait_until("a run", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.cancel(w.fake.as_ref(), "K-3").unwrap();
        wait_until("the cancel", || {
            w.status("K-3") == Some(Status::Cancelled) && w.idle()
        });
        // It is told right after the run has left the queue.
        wait_until("both", || lock(&w.fake.finished).len() == 2);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*lock(&w.fake.finished), ["K-1", "K-1"]);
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
        let repos = w.state("K-1").unwrap().repos;
        assert_eq!(repos.len(), 1);
        assert!(!repos[0].indexed);
        let md = w.runner.store.read_result("K-1").unwrap();
        assert!(
            md.contains("- a @ ") && md.contains("no code index"),
            "{md}"
        );
    }

    #[test]
    fn run_without_repo_root_fails_cleanly() {
        let w = world(false);
        w.runner.run_now(w.deps(), "K-1").unwrap();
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
        // A manual run starts alone: the restored runs keep waiting, though
        // there is room for one more and the manual run's finish pumps again.
        w.runner.run_now(w.deps(), "K-9").unwrap();
        wait_until("manual run", || {
            w.status("K-9") == Some(Status::Done) && lock(&w.runner.inner).running.is_empty()
        });
        assert_eq!(w.fake.calls().len(), 2);
        assert_eq!(w.queued(), ["K-1", "K-2"]);
        assert_eq!(w.status("K-1"), Some(Status::Queued));
        // Run on a restored task makes it manual: it starts, K-2 waits.
        w.runner.run_now(w.deps(), "K-1").unwrap();
        wait_until("K-1 run", || {
            w.status("K-1") == Some(Status::Done) && lock(&w.runner.inner).running.is_empty()
        });
        assert_eq!(w.fake.calls().len(), 4);
        assert_eq!(w.queued(), ["K-2"]);
        // Automatic analysis turned on: the next board starts the rest.
        lock(&w.fake.cfg).analysis.enabled = true;
        w.runner.observe(&board, w.deps());
        wait_until("K-2 run", || {
            w.status("K-2") == Some(Status::Done) && w.idle()
        });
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
    fn user_cancelled_todo_waits_for_a_manual_run() {
        let w = world(true);
        w.save(AnalysisState {
            key: "K-1".into(),
            status: Status::Cancelled,
            cancelled_by_user: true,
            seen_updated: Some("u1".into()),
            ..Default::default()
        });
        // No edit: neither the boards nor a restart queue it.
        let board = [issue("K-1", "new", "u1")];
        w.runner.observe(&board, w.deps());
        w.runner.startup(w.deps());
        w.runner.observe(&board, w.deps());
        assert!(w.idle());
        // A Jira edit, then the debounce passes: still not queued.
        let board = [issue("K-1", "new", "u2")];
        w.runner.observe(&board, w.deps());
        let mut st = w.state("K-1").unwrap();
        assert_eq!(st.seen_updated.as_deref(), Some("u2"));
        st.pending_hash = Some("h".into());
        st.pending_since = Some(now() - 3600);
        w.save(st);
        w.runner.observe(&board, w.deps());
        w.runner.observe(&[issue("K-1", "new", "u3")], w.deps());
        assert!(w.idle());
        assert_eq!(w.status("K-1"), Some(Status::Cancelled));
        assert!(w.fake.calls().is_empty());
        // The user's Run does.
        w.runner.run_now(w.deps(), "K-1").unwrap();
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
    }

    #[test]
    fn failed_lookup_changes_nothing_until_it_succeeds() {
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
        assert_eq!(w.fake.context_calls.load(Ordering::SeqCst), 1);
        assert_eq!(w.state("K-1").unwrap().seen_updated.as_deref(), Some("u1"));
        w.fake.context_fails.store(false, Ordering::SeqCst);
        w.runner.observe(&board, w.deps());
        assert_eq!(w.fake.context_calls.load(Ordering::SeqCst), 2);
        let st = w.state("K-1").unwrap();
        assert!(st.outdated);
        assert_eq!(st.seen_updated.as_deref(), Some("u2"));
    }

    #[test]
    fn queue_changes_are_reported() {
        let w = world(true);
        let events = || w.fake.queue_events.load(Ordering::SeqCst);
        w.runner.enqueue(w.fake.as_ref(), "K-1", false).unwrap();
        w.runner.enqueue(w.fake.as_ref(), "K-2", false).unwrap();
        assert_eq!(events(), 2);
        // Already there, or already first: nothing moved.
        w.runner.enqueue(w.fake.as_ref(), "K-1", false).unwrap();
        w.runner.enqueue(w.fake.as_ref(), "K-1", true).unwrap();
        assert_eq!(events(), 2);
        w.runner.enqueue(w.fake.as_ref(), "K-2", true).unwrap();
        assert_eq!(events(), 3);
        w.runner.cancel(w.fake.as_ref(), "K-2").unwrap();
        w.runner.cancel(w.fake.as_ref(), "K-2").unwrap();
        assert_eq!(events(), 4);
        w.runner.pump(w.deps());
        assert_eq!(events(), 5);
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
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
    fn user_cancel_then_quit_stays_cancelled() {
        let w = world(true);
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.start("K-1");
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        w.runner.cancel(w.fake.as_ref(), "K-1").unwrap();
        w.runner.shutdown();
        let st = w.state("K-1").unwrap();
        assert_eq!(st.status, Status::Cancelled);
        assert!(st.cancelled_by_user);
        w.runner.startup(w.deps());
        assert!(w.idle());
    }

    #[test]
    fn user_cancel_survives_a_run_that_outlives_the_quit() {
        let w = world(true);
        let restart = || {
            let r = Arc::new(Runner::new(
                Store::new(w._tmp.path().join("analysis")),
                w._tmp.path().join("worktrees"),
            ));
            r.startup(w.deps());
            let queued: Vec<String> = lock(&r.inner).queue.iter().map(|e| e.key.clone()).collect();
            (queued, r.store.load("K-1").unwrap())
        };
        w.fake.blocked.store(true, Ordering::SeqCst);
        w.fake.deaf.store(true, Ordering::SeqCst);
        lock(&w.fake.cfg).analysis.enabled = false;
        w.runner.run_now(w.deps(), "K-1").unwrap();
        wait_until("running", || w.fake.in_flight.load(Ordering::SeqCst) == 1);
        // Cancelled, then the app quits before the run ends.
        w.runner.cancel(w.fake.as_ref(), "K-1").unwrap();
        let st = w.state("K-1").unwrap();
        assert_eq!(st.status, Status::Running);
        assert!(st.cancelled_by_user);
        w.runner.shutdown();
        let (queued, st) = restart();
        assert!(queued.is_empty());
        assert_eq!(st.status, Status::Cancelled);
        assert!(st.cancelled_by_user);
        // Run after the Cancel: the next start queues it again.
        w.save(AnalysisState {
            status: Status::Running,
            ..st
        });
        // The deaf run still holds K-1 in `running`.
        w.runner.cancel(w.fake.as_ref(), "K-1").unwrap();
        w.runner.rerun(w.fake.as_ref(), "K-1").unwrap();
        assert!(!w.state("K-1").unwrap().cancelled_by_user);
        let (queued, st) = restart();
        assert_eq!(queued, ["K-1"]);
        assert_eq!(st.status, Status::Queued);
        w.fake.deaf.store(false, Ordering::SeqCst);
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
        let summaries = w
            .runner
            .summaries(&["K-1".into(), "K-2".into(), "..".into()]);
        assert_eq!(summaries.len(), 1);
        assert!(summaries["K-1"].outdated);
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
        assert!(st.pending_since.is_some() && st.outdated);
        st.pending_since = Some(now() - 601);
        w.runner.store.save(&st).unwrap();
        w.runner.observe(&[issue("K-1", "new", "u2")], w.deps());
        wait_until("done", || w.status("K-1") == Some(Status::Done) && w.idle());
        let st = w.state("K-1").unwrap();
        assert_eq!(st.pending_since, None);
        assert!(!st.outdated);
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
