//! One worker thread owns every run: it takes what happened from a channel,
//! lets the engine decide, saves, and only then does what follows from it. So
//! the events of a chat are applied in their order, and one that comes while
//! its step is being started waits until the step knows its chat.
//!
//! No lock is held while the worker calls the `World`, and nothing but what goes
//! through `wait_for` (`ask`, `start_over`, `hand_over`, `close`, and `approve` and
//! `add_repos`, which ask) waits for the worker: the chat manager calls
//! `chat_event` with a chat locked.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::agents::Agent;
pub(super) use super::engine::APPROVED;
use super::engine::{Action, Commits, Event, News, Owed, PipeState, Place, Reviewed, Run, StepRun};
use super::factory::{self, Hold, Pick};
use super::findings::Report;
use super::places::{self, PlaceChoice};
use super::prompts;
use super::result::WantedRepo;
use super::revmux::{Failure, Job};
use super::scheme::{PipeKind, PipeStep, Scheme};
use super::store::RunStore;
use super::stored::{self, Touched};
use crate::analysis::agent::{Cancel, CancelReason};
use crate::chat::manager::{ChatError, Quiet, Taken, TurnEnd};
use crate::commands::{CmdError, safe_component};
use crate::config::{PipelineConfig, lock};
use crate::jira::{Issue, TaskKind};
use crate::{git, pulls, review};

const TICK: Duration = Duration::from_secs(30);
/// After how long without a word a working chat is called silent.
const SILENT: Duration = Duration::from_secs(600);
/// The same in a turn beside commands or agents in the background, which it may
/// be waiting for. Not without end: one of them may be a server.
const SILENT_BESIDE_WORK: Duration = Duration::from_secs(1800);
/// How long `shutdown` waits for what is being done.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
/// How often a call that waits for the worker looks whether jirmux quits.
const ANSWER_POLL: Duration = Duration::from_millis(100);

const NOT_STARTED: &str = "The factory is not loaded yet";
const QUITTING: &str = "jirmux is quitting";
pub(super) const NOT_ANALYSED: &str = "The task has to be analysed first";
const WORKER_FAILED: &str = "The factory could not do this: see its state and try again";

/// The rest of the app, as the pipelines see it. Called on the worker's thread
/// with nothing locked, but for `make_places` and `review`. The calls may be slow and may lead to `chat_event` or
/// `post`, but to nothing that waits for that same thread (see `wait_for`).
pub trait World: Send + Sync + 'static {
    fn config(&self) -> PipelineConfig;
    /// The scheme for a task of `kind`, checked, and the agents it uses, all
    /// readable.
    fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String>;
    /// When the task's analysis was finished, and its file. The last one that
    /// was, also while it is made again: a step may start meanwhile.
    fn analysis(&self, key: &str) -> Option<(i64, PathBuf)>;
    /// Makes a chat, without a message. `agent` has the access of the step.
    fn start_chat(&self, issue: &Issue, step: &PipeStep, agent: &Agent) -> Result<String, String>;
    /// Once it is `Ok`, the end of the turn it names comes as an event, also when
    /// the process cannot be started, and tells whether the message was read: one
    /// that a dying process did not take was not. An error means that the message was
    /// refused, and no event follows from it; `gone`: there is no such chat.
    fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError>;
    /// The last turn of the chat, begun or awaited; 0 when there was none. Its end
    /// comes as an event, or has come: it may not be applied yet.
    fn stop_chat(&self, chat: &str) -> u64;
    /// A turn that belongs to no run has ended, `failed` or well: nobody else
    /// tells the user.
    fn unheard(&self, chat: &str, failed: bool);
    /// For how long nothing has come from a turn that does not wait for the user,
    /// from the background work a turn has left, or from a turn that a waiting
    /// message is to start.
    fn quiet_for(&self, chat: &str) -> Option<Quiet>;
    /// The worktrees of the repositories an accepted solution needs, made if the
    /// rule lets them be. Called on a thread of its own: git may be slow.
    fn make_places(&self, key: &str, wanted: &[WantedRepo]) -> Result<Vec<Place>, Hold>;
    /// Has the commits of one repository reviewed; what is stopped by `cancel` leaves
    /// nothing running. Called on a thread of its own: it takes minutes.
    fn review(
        &self,
        key: &str,
        job: &Job,
        cancel: &Cancel,
        on_stage: &dyn Fn(&str),
    ) -> Result<Report, Failure>;
    /// The task's run or error is another one now.
    fn changed(&self, key: &str);
    /// `step`: the id of the step the news is about.
    fn notify(&self, issue: &Issue, news: News, step: &str);
    fn now(&self) -> i64;
}

type Answer = Sender<Result<(), String>>;

/// Why a run is made.
#[derive(Clone, Copy, PartialEq)]
enum Begin {
    /// Only a solution, by itself after an analysis.
    Prepare,
    /// Anew, handed over if the run there was is.
    Over,
    /// The user has the task done. `replace_broken`: from the tab, which tells
    /// of a run there that cannot be read.
    HandOver { replace_broken: bool },
}

enum Message {
    Event {
        key: String,
        event: Event,
        answer: Option<Answer>,
    },
    Chat {
        chat: String,
        event: Event,
    },
    Start {
        issue: Box<Issue>,
        how: Begin,
        answer: Answer,
    },
    Close {
        key: String,
        answer: Answer,
    },
    AnalysisDone(String),
    Observe(Vec<Issue>),
    Seen(String),
    Tick,
    /// Only wakes the worker.
    Quit,
}

/// What is told by `error`.
enum Trouble {
    /// `run.json` cannot be used, and there is no run.
    Broken(String),
    /// The run is ahead of its file.
    Unsaved(String),
    /// A bug: an event was lost.
    Crashed(String),
}

#[derive(Default)]
struct Gate {
    started: bool,
    /// Why they will not start as long as jirmux runs.
    refused: Option<String>,
    /// See `lock_alone`: held until the process ends.
    alone: Option<File>,
    stopped: bool,
    /// The worker applies an event or performs an action.
    busy: bool,
}

pub struct Pipelines {
    store: RunStore,
    outbox: Sender<Message>,
    /// Until `startup` gives it to the worker.
    inbox: Mutex<Option<Receiver<Message>>>,
    /// Written by the worker alone.
    runs: Mutex<BTreeMap<String, Run>>,
    troubles: Mutex<HashMap<String, Trouble>>,
    gate: Mutex<Gate>,
    idle: Condvar,
    /// The tasks whose worktrees are being made, or whose pipeline is closed.
    claims: Mutex<BTreeMap<String, Doing>>,
    /// The reviews that go on, by task. One that was stopped is here until its last
    /// process is gone.
    reviews: Mutex<BTreeMap<String, Cancel>>,
    review_over: Condvar,
    tick: Duration,
}

/// What a claim is held for, told to who comes second.
#[derive(Clone, Copy)]
enum Doing {
    Making,
    Closing,
}

/// While it lives, no other worktrees are made for the task.
struct Claim<'a> {
    pipes: &'a Pipelines,
    key: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lock(&self.pipes.claims).remove(&self.key);
    }
}

/// A review that goes on, until it is dropped.
struct Reviewing {
    pipes: Arc<Pipelines>,
    key: String,
}

impl Drop for Reviewing {
    fn drop(&mut self) {
        lock(&self.pipes.reviews).remove(&self.key);
        self.pipes.review_over.notify_all();
    }
}

/// While it lives, `shutdown` waits.
struct Busy<'a>(&'a Pipelines);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(&self.0.gate).busy = false;
        self.0.idle.notify_all();
    }
}

impl Pipelines {
    pub fn new(store: RunStore) -> Arc<Self> {
        Self::with_tick(store, TICK)
    }

    fn with_tick(store: RunStore, tick: Duration) -> Arc<Self> {
        let (outbox, inbox) = mpsc::channel();
        Arc::new(Pipelines {
            store,
            outbox,
            inbox: Mutex::new(Some(inbox)),
            runs: Mutex::default(),
            troubles: Mutex::default(),
            gate: Mutex::default(),
            idle: Condvar::new(),
            claims: Mutex::default(),
            reviews: Mutex::default(),
            review_over: Condvar::new(),
            tick,
        })
    }

    /// Loads the runs and starts the worker, which first tells each of them
    /// that jirmux was restarted. What was posted before comes after that.
    pub fn startup(self: &Arc<Self>, world: Arc<dyn World>) {
        let Some(inbox) = lock(&self.inbox).take() else {
            return;
        };
        for (key, run) in self.store.load_all() {
            match run {
                Ok(run) => {
                    lock(&self.runs).insert(key, run);
                }
                Err(e) => {
                    lock(&self.troubles).insert(key, Trouble::Broken(e));
                }
            }
        }
        lock(&self.gate).started = true;
        let worker = Worker {
            pipes: self.clone(),
            world,
            board: None,
        };
        std::thread::spawn(move || worker.run(inbox));
    }

    /// Before `startup`: no other jirmux has the pipelines.
    pub fn hold(&self, alone: File) {
        lock(&self.gate).alone = Some(alone);
    }

    /// In place of `startup`: nothing is loaded, started or written, and who
    /// asks is told `why`. The turns of agents' chats are nobody's here, so they
    /// are given back.
    pub fn refuse(self: &Arc<Self>, why: String, world: Arc<dyn World>) {
        let Some(inbox) = lock(&self.inbox).take() else {
            return;
        };
        lock(&self.gate).refused = Some(why);
        let pipes = self.clone();
        std::thread::spawn(move || {
            for message in inbox {
                match message {
                    Message::Quit => return,
                    Message::Chat {
                        chat,
                        event: Event::TurnEnded(end),
                    } => pipes.give_back(&*world, &chat, &end),
                    _ => {}
                }
            }
        });
    }

    pub fn refused(&self) -> Option<String> {
        lock(&self.gate).refused.clone()
    }

    /// The end of a turn that belongs to no run.
    fn give_back(&self, world: &dyn World, chat: &str, end: &TurnEnd) {
        // What was stopped is no news.
        if !end.stopped
            && let Some(_busy) = self.enter()
        {
            world.unheard(chat, end.error.is_some());
        }
    }

    /// Does not wait. An event for a task without a run is dropped.
    pub fn post(&self, key: &str, event: Event) {
        self.tell(Message::Event {
            key: key.into(),
            event,
            answer: None,
        });
    }

    /// Waits until the event is applied, not for what follows from it.
    pub fn ask(&self, key: &str, event: Event) -> Result<(), String> {
        self.wait_for(|answer| Message::Event {
            key: key.into(),
            event,
            answer: Some(answer),
        })
    }

    /// By the user, who is told when it cannot be.
    pub fn check_again(&self, key: &str) -> Result<(), String> {
        if let Some(run) = self.run(key) {
            commits(&run.places)?;
        }
        self.ask(key, Event::CheckAgain)
    }

    /// Does not wait. The end of a turn that belongs to no step is given back
    /// to its chat (`World::unheard`), other events of such chats are dropped.
    pub fn chat_event(&self, chat: &str, event: Event) {
        self.tell(Message::Chat {
            chat: chat.into(),
            event,
        });
    }

    /// Replaces a run whose solution is not approved yet.
    pub fn start_over(&self, issue: &Issue) -> Result<(), String> {
        self.begin(issue, Begin::Over)
    }

    #[cfg(test)]
    pub fn prepare(&self, issue: &Issue) -> Result<(), String> {
        self.begin(issue, Begin::Prepare)
    }

    fn begin(&self, issue: &Issue, how: Begin) -> Result<(), String> {
        self.wait_for(|answer| Message::Start {
            issue: Box::new(issue.clone()),
            how,
            answer,
        })
    }

    /// The user hands the task over, whose pipeline is started if there is none;
    /// one with the steps of another kind of task is made anew, unless it is
    /// approved. `replace_broken`: also in place of one that cannot be read.
    pub fn hand_over(&self, issue: &Issue, replace_broken: bool) -> Result<(), String> {
        self.begin(issue, Begin::HandOver { replace_broken })
    }

    /// The user approves the solution they saw, the first or an offered one,
    /// and the worktrees in `choices`, which are made here: on the thread of who
    /// calls, with nothing locked. `plan_changed`: what they saw is no more.
    /// `picks`: the options they take; without one, what is recommended.
    pub fn approve(
        &self,
        key: &str,
        version: u32,
        choices: &[PlaceChoice],
        picks: &[Pick],
        root: Option<&Path>,
        worktrees_root: &Path,
    ) -> Result<(), CmdError> {
        let wanted = |run: &Run| Some(run.to_approve(version).ok()?.repos.clone());
        if let Ok(solution) = self.run_to_change(key)?.to_approve(version) {
            // Before anything is made.
            factory::choose(solution, picks, &[])?;
        }
        self.agree(key, choices, root, worktrees_root, wanted, |places| {
            Event::Approved {
                version,
                places,
                picks: picks.to_vec(),
            }
        })
    }

    /// The user lets a step have the repositories it asks for, as `approve`.
    pub fn add_repos(
        &self,
        key: &str,
        step: &str,
        choices: &[PlaceChoice],
        root: Option<&Path>,
        worktrees_root: &Path,
    ) -> Result<(), CmdError> {
        let wanted = |run: &Run| Some(run.asked_for_repos(step).ok()?.to_vec());
        self.agree(key, choices, root, worktrees_root, wanted, |places| {
            Event::ReposAdded {
                step: step.into(),
                places,
            }
        })
    }

    /// Makes the worktrees of what is `wanted` and tells the run by `event`.
    /// `None`: nothing is wanted any more.
    fn agree(
        &self,
        key: &str,
        choices: &[PlaceChoice],
        root: Option<&Path>,
        worktrees_root: &Path,
        wanted: impl Fn(&Run) -> Option<Vec<WantedRepo>>,
        event: impl FnOnce(Vec<Place>) -> Event,
    ) -> Result<(), CmdError> {
        let _claim = self.claim(key, Doing::Making)?;
        let run = self.run_to_change(key)?;
        let repos = wanted(&run).ok_or_else(CmdError::plan_changed)?;
        let places = places_for(&run, &repos, choices, root, worktrees_root)?;
        self.ask(key, event(places)).map_err(|e| {
            // Something else may be wanted since git began to work.
            let now = self.run(key).and_then(|run| wanted(&run));
            match now == Some(repos) {
                true => e.into(),
                false => CmdError::plan_changed(),
            }
        })
    }

    /// The user does not want the pipeline: its agents stop, and it is
    /// forgotten until they start another. The file is kept, as `run.closed`,
    /// and so are the chats and the worktrees.
    pub fn close(&self, key: &str) -> Result<(), CmdError> {
        let _claim = self.claim(key, Doing::Closing)?;
        let key = key.to_string();
        Ok(self.wait_for(|answer| Message::Close { key, answer })?)
    }

    /// Worktrees of a task are made by one click at a time, and not while its
    /// pipeline is closed.
    fn claim(&self, key: &str, doing: Doing) -> Result<Claim<'_>, CmdError> {
        let mut claims = lock(&self.claims);
        if let Some(other) = claims.get(key) {
            let e = match other {
                Doing::Making => format!("The worktrees of {key} are being made"),
                Doing::Closing => format!("The factory is closing {key}"),
            };
            return Err(CmdError::new("busy", e));
        }
        claims.insert(key.into(), doing);
        Ok(Claim {
            pipes: self,
            key: key.into(),
        })
    }

    /// Refuses what `ask` would, before anything is made.
    fn run_to_change(&self, key: &str) -> Result<Run, String> {
        self.at_work()?;
        self.run(key).ok_or_else(|| no_pipeline(key))
    }

    pub fn analysis_done(&self, key: &str) {
        self.tell(Message::AnalysisDone(key.into()));
    }

    pub fn observe(&self, board: &[Issue]) {
        self.tell(Message::Observe(board.to_vec()));
    }

    pub fn run(&self, key: &str) -> Option<Run> {
        lock(&self.runs).get(key).cloned()
    }

    pub fn error(&self, key: &str) -> Option<String> {
        lock(&self.troubles).get(key).map(|t| match t {
            Trouble::Broken(e) | Trouble::Unsaved(e) | Trouble::Crashed(e) => e.clone(),
        })
    }

    /// Every task with a run or an error.
    pub fn keys(&self) -> BTreeSet<String> {
        let mut keys: BTreeSet<_> = lock(&self.runs).keys().cloned().collect();
        keys.extend(lock(&self.troubles).keys().cloned());
        keys
    }

    /// By key.
    pub fn all(&self) -> Vec<Run> {
        lock(&self.runs).values().cloned().collect()
    }

    /// A ready run was looked at.
    pub fn seen(&self, key: &str) {
        self.tell(Message::Seen(key.into()));
    }

    /// From here on no event is taken, nothing is saved and nothing is sent:
    /// the chats a quit stops would pass for stopped by the user. The reviews are
    /// stopped. Returns when what is being done is over, or after a short wait.
    pub fn shutdown(&self) {
        let mut gate = lock(&self.gate);
        gate.stopped = true;
        self.tell(Message::Quit);
        let waited = self
            .idle
            .wait_timeout_while(gate, SHUTDOWN_WAIT, |gate| gate.busy);
        drop(waited);
        // From here on none begins.
        let reviews = lock(&self.reviews);
        for cancel in reviews.values() {
            cancel.cancel(CancelReason::Shutdown);
        }
        // They get their time also after a slow end of the rest.
        let _ = self
            .review_over
            .wait_timeout_while(reviews, SHUTDOWN_WAIT, |reviews| !reviews.is_empty());
    }

    fn stop_review(&self, key: &str) {
        if let Some(cancel) = lock(&self.reviews).get(key) {
            cancel.cancel(CancelReason::User);
        }
    }

    /// The folder of the task's run.
    pub fn dir(&self, key: &str) -> std::io::Result<PathBuf> {
        self.store.dir(key)
    }

    /// Whoever asks learns of a lost message by the answer that never comes.
    fn tell(&self, message: Message) {
        let _ = self.outbox.send(message);
    }

    /// Never from the worker's thread, nor with a chat locked: the worker may
    /// need that chat before it answers.
    fn wait_for(&self, message: impl FnOnce(Answer) -> Message) -> Result<(), String> {
        self.at_work()?;
        let (answer, answered) = mpsc::channel();
        self.tell(message(answer));
        loop {
            match answered.recv_timeout(ANSWER_POLL) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) if !self.stopped() => {}
                // It may have come just before the end.
                Err(_) => {
                    let why = if self.stopped() {
                        QUITTING
                    } else {
                        WORKER_FAILED
                    };
                    return answered.try_recv().unwrap_or_else(|_| Err(why.into()));
                }
            }
        }
    }

    fn at_work(&self) -> Result<(), String> {
        let gate = lock(&self.gate);
        if gate.stopped {
            return Err(QUITTING.into());
        }
        if let Some(why) = &gate.refused {
            return Err(why.clone());
        }
        if !gate.started {
            return Err(NOT_STARTED.into());
        }
        Ok(())
    }

    fn stopped(&self) -> bool {
        lock(&self.gate).stopped
    }

    /// Asked before each thing the worker does; `None` once jirmux quits. Not
    /// to be asked again while the answer lives.
    fn enter(&self) -> Option<Busy<'_>> {
        let mut gate = lock(&self.gate);
        if gate.stopped {
            return None;
        }
        gate.busy = true;
        Some(Busy(self))
    }
}

struct Worker {
    pipes: Arc<Pipelines>,
    world: Arc<dyn World>,
    /// The last one observed.
    board: Option<Vec<Issue>>,
}

impl Worker {
    fn run(mut self, inbox: Receiver<Message>) {
        for run in self.pipes.all() {
            self.handle(&run.issue.key, Event::Restarted, None);
        }
        let mut tick = Instant::now() + self.pipes.tick;
        // One step is started at a time, so that a Pause is not kept waiting.
        let mut more = true;
        while !self.pipes.stopped() {
            let wait = match more {
                true => Duration::ZERO,
                false => tick.saturating_duration_since(Instant::now()),
            };
            let message = match inbox.recv_timeout(wait) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) if Instant::now() >= tick => Some(Message::Tick),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if matches!(message, Some(Message::Tick)) {
                tick = Instant::now() + self.pipes.tick;
            }
            // What may fail for one task is caught where it is done; this is
            // for the rest.
            if let Some(message) = message {
                let _ = caught(|| self.take(message));
            }
            more = caught(|| self.start_next()).unwrap_or(false);
        }
    }

    fn take(&mut self, message: Message) {
        match message {
            Message::Event { key, event, answer } => {
                self.handle(&key, event, answer);
            }
            Message::Chat { chat, event } => {
                let key = lock(&self.pipes.runs)
                    .iter()
                    .find(|(_, run)| run.chat_step(&chat).is_some())
                    .map(|(key, _)| key.clone());
                match (key, event) {
                    (Some(key), event) => _ = self.handle(&key, event, None),
                    (None, Event::TurnEnded(end)) => {
                        self.pipes.give_back(&*self.world, &chat, &end);
                    }
                    _ => {}
                }
            }
            Message::Start { issue, how, answer } => {
                let hand_over = matches!(how, Begin::HandOver { .. });
                let run = self.pipes.run(&issue.key);
                if hand_over && run.is_some_and(|run| !run.is_not_for(issue.kind)) {
                    self.handle(&issue.key, Event::HandOver, Some(answer));
                } else {
                    let _ = answer.send(self.start(*issue, how));
                }
            }
            Message::Close { key, answer } => {
                let _ = answer.send(self.close(&key));
            }
            Message::AnalysisDone(key) => self.analysis_done(&key),
            Message::Observe(board) => self.observe(board),
            Message::Seen(key) => self.edit(&key, |run| run.seen |= run.is_ready()),
            Message::Tick => self.tick(),
            Message::Quit => {}
        }
    }

    /// Applies the event, does what follows from it, and applies what that
    /// leads to. Whether the event itself was taken.
    fn handle(&self, key: &str, event: Event, mut answer: Option<Answer>) -> bool {
        let mut taken = None;
        let mut events = VecDeque::from([event]);
        while let Some(event) = events.pop_front() {
            let applied = self.apply(key, event);
            taken.get_or_insert(applied.is_ok());
            let (told, actions) = match applied {
                Ok(actions) => (Ok(()), actions),
                Err(e) => (Err(e), Vec::new()),
            };
            if let Some(answer) = answer.take() {
                let _ = answer.send(told);
            }
            let follows = actions.into_iter().filter_map(|a| self.perform(key, a));
            events.extend(follows);
        }
        taken == Some(true)
    }

    fn apply(&self, key: &str, event: Event) -> Result<Vec<Action>, String> {
        let _busy = self.pipes.enter().ok_or(QUITTING)?;
        let before = self.pipes.run(key);
        let before = before.ok_or_else(|| no_pipeline(key))?;
        let mut run = before.clone();
        let applied = caught(|| run.apply(event, self.world.now())).unwrap_or_else(|e| {
            // Not in place of `Unsaved`, which has the run saved again.
            let mut troubles = lock(&self.pipes.troubles);
            let new = || Trouble::Crashed(e.clone());
            troubles.entry(key.into()).or_insert_with(new);
            drop(troubles);
            self.changed(key);
            Err(e)
        });
        let actions = applied?;
        let changed = run != before;
        self.keep(run, changed);
        Ok(actions)
    }

    /// A change that needs no decision of the engine.
    fn edit(&self, key: &str, change: impl FnOnce(&mut Run)) {
        let Some(_busy) = self.pipes.enter() else {
            return;
        };
        let Some(before) = self.pipes.run(key) else {
            return;
        };
        let mut run = before.clone();
        change(&mut run);
        let changed = run != before;
        self.keep(run, changed);
    }

    /// Saves the run and shows it. One that cannot be saved goes on all the
    /// same, and is saved with the next event, changed by it or not.
    fn keep(&self, run: Run, changed: bool) {
        let key = run.issue.key.clone();
        if !changed && !self.unsaved(&key) {
            return;
        }
        let saved = self.pipes.store.save(&run);
        lock(&self.pipes.runs).insert(key.clone(), run);
        match saved {
            Ok(()) => lock(&self.pipes.troubles).remove(&key),
            Err(e) => {
                let e = format!("Cannot save the state of the task: {e}");
                lock(&self.pipes.troubles).insert(key.clone(), Trouble::Unsaved(e))
            }
        };
        self.changed(&key);
    }

    fn unsaved(&self, key: &str) -> bool {
        let troubles = lock(&self.pipes.troubles);
        matches!(troubles.get(key), Some(Trouble::Unsaved(_)))
    }

    fn changed(&self, key: &str) {
        let _ = caught(|| self.world.changed(key));
    }

    /// What it leads to, if anything: what became of every message, stop and
    /// check has to be told to the engine, or the step would hang.
    fn perform(&self, key: &str, action: Action) -> Option<Event> {
        let _busy = self.pipes.enter()?;
        let run = self.pipes.run(key)?;
        match action {
            Action::Send { chat, text, what } => Some(self.send(&run, chat, what, || text)),
            Action::StopChat { chat } => {
                let turn = caught(|| self.world.stop_chat(&chat)).unwrap_or(0);
                Some(Event::Stopping { chat, turn })
            }
            Action::CheckClean { step, check } => {
                let look = || {
                    let repos = uncommitted(&run.places)?;
                    let commits = commits(&run.places)?;
                    let touched = match run.looks_for_data(&step) && repos.is_empty() {
                        true => touched(&run.places)?,
                        false => Vec::new(),
                    };
                    Ok((repos, commits, touched))
                };
                Some(match look() {
                    Ok((repos, commits, touched)) if repos.is_empty() => Event::Clean {
                        step,
                        check,
                        commits,
                        touched,
                    },
                    Ok((repos, ..)) => Event::Dirty { step, check, repos },
                    Err(message) => Event::CheckFailed {
                        step,
                        check,
                        message,
                    },
                })
            }
            // What cannot be read now is told when the step ends.
            Action::ReadCommits => come_beside(&run).ok(),
            Action::Review { step, check } => {
                self.review(&run, step, check);
                None
            }
            Action::StopReview => {
                self.pipes.stop_review(key);
                None
            }
            Action::Accept { version, check } => {
                self.accept(&run, version, check);
                None
            }
            Action::Notify { news, step } => {
                if run.counts_for_user() {
                    let _ = caught(|| self.world.notify(&run.issue, news, &step));
                }
                None
            }
        }
    }

    /// Makes the worktrees of the solution on a thread of its own, which always
    /// answers: the approval waits for it.
    fn accept(&self, run: &Run, version: u32, check: u32) {
        let (pipes, world) = (self.pipes.clone(), self.world.clone());
        let key = run.issue.key.clone();
        let wanted = run.proposed().map(|s| s.repos.clone()).unwrap_or_default();
        std::thread::spawn(move || {
            let not_made = |message| {
                Err(Hold::Worktree {
                    repo: None,
                    message,
                })
            };
            let make = || match pipes.claim(&key, Doing::Making) {
                Ok(_claim) => world.make_places(&key, &wanted),
                Err(e) => not_made(e.message),
            };
            // The claim is given back by now: another check may follow at once.
            let event = match caught(make).unwrap_or_else(not_made) {
                Ok(places) => Event::Accepted {
                    version,
                    check,
                    places,
                },
                Err(hold) => Event::NotAccepted {
                    version,
                    check,
                    hold,
                },
            };
            pipes.post(&key, event);
        });
    }

    /// Has all commits of the run reviewed, on a thread of its own, which always
    /// answers. One review is begun of a task at a time: see `next`.
    fn review(&self, run: &Run, step: String, check: u32) {
        let (pipes, world, run) = (self.pipes.clone(), self.world.clone(), run.clone());
        let key = run.issue.key.clone();
        let cancel = Cancel::default();
        lock(&pipes.reviews).insert(key.clone(), cancel.clone());
        let going_on = Reviewing {
            pipes: pipes.clone(),
            key: key.clone(),
        };
        std::thread::spawn(move || {
            let look = || {
                review_all(&run, |job| {
                    if cancel.is_cancelled() {
                        return Err(Failure::Stopped);
                    }
                    let on_stage = |stage: &str| {
                        let event = Event::ReviewStage {
                            step: step.clone(),
                            check,
                            repo: job.repo.clone(),
                            stage: stage.into(),
                        };
                        pipes.post(&key, event);
                    };
                    world.review(&key, job, &cancel, &on_stage)
                })
            };
            let outcome = caught(look).unwrap_or_else(|e| Err(Failure::Other(e)));
            // The answer lets the worker begin another at once.
            drop(going_on);
            let event = Event::ReviewEnded {
                step,
                check,
                outcome,
            };
            pipes.post(&key, event);
        });
    }

    fn send(
        &self,
        run: &Run,
        chat: String,
        what: Vec<Owed>,
        text: impl FnOnce() -> String,
    ) -> Event {
        let sent = caught(|| self.world.send(&chat, &run.issue, &text()));
        match sent.unwrap_or_else(|e| Err(ChatError::new("error", e))) {
            Ok(taken) => Event::Sent { chat, taken, what },
            Err(e) if e.code == "gone" => Event::ChatMissing { chat },
            Err(error) => Event::NotTaken { chat, error },
        }
    }

    /// Starts the most urgent step that may start now. Whether another may be
    /// tried at once.
    fn start_next(&self) -> bool {
        let Some((run, step)) = self.next() else {
            return false;
        };
        let key = &run.issue.key;
        if step.kind == PipeKind::Revmux {
            let tokens = self.world.config().tokens_for_reviews();
            let step = step.id;
            return self.handle(key, Event::ReviewBegan { step, tokens }, None);
        }
        let (chat, analysis) = match self.chat_for(&run, &step) {
            Some(Ok(found)) => found,
            Some(Err(message)) => {
                let step = step.id;
                return self.handle(key, Event::StartFailed { step, message }, None);
            }
            None => return false,
        };
        let began = Event::Began {
            step: step.id.clone(),
            chat: chat.clone(),
        };
        // Refused when the step may not start any more: then it is not told to.
        let Ok(actions) = self.apply(key, began) else {
            return false;
        };
        let sent = self.pipes.enter().and_then(|_busy| {
            let run = self.pipes.run(key)?;
            // The first message says all.
            let what = run.steps.get(&step.id)?.owed.clone();
            Some(self.send(&run, chat, what, || {
                prompts::first_message(&run, &step, &analysis)
            }))
        });
        let follows: Vec<_> = actions
            .into_iter()
            .filter_map(|action| self.perform(key, action))
            .collect();
        for event in sent.into_iter().chain(follows) {
            self.handle(key, event, None);
        }
        true
    }

    /// The limits count what works now, whatever set it to work: a step that
    /// goes on is never refused, and may exceed them.
    fn next(&self) -> Option<(Run, PipeStep)> {
        let runs = self.pipes.all();
        let now = self.world.now();
        let limited = |s: &StepRun| s.why.as_ref().is_some_and(|why| why.holds_everyone(now));
        if runs.iter().any(|run| run.steps.values().any(limited)) {
            return None;
        }
        let mut architects = 0;
        let mut tasks = BTreeSet::new();
        for run in &runs {
            let working = run.steps.iter();
            for (id, _) in working.filter(|(_, s)| s.state == PipeState::Working) {
                match run.scheme.past_approval(id) {
                    true => _ = tasks.insert(&run.issue.key),
                    false => architects += 1,
                }
            }
        }
        let config = self.world.config();
        let reviews: BTreeSet<_> = lock(&self.pipes.reviews).keys().cloned().collect();
        let may_review = |run: &Run, id: &str| {
            let free = reviews.len() < config.reviews.max(1) as usize;
            !run.is_review(id) || free && !reviews.contains(&run.issue.key)
        };
        let has_place = |run: &Run, id: &str| match run.scheme.past_approval(id) {
            true => tasks.contains(&run.issue.key) || tasks.len() < config.tasks.max(1) as usize,
            false => architects < config.architects.max(1),
        };
        let (_, run, id) = runs
            .iter()
            .flat_map(|run| run.startable().into_iter().map(move |id| (run, id)))
            // Queued before the task was done.
            .filter(|(run, id)| !run.held_as_done(id))
            .filter(|(run, id)| has_place(run, id) && may_review(run, id))
            .map(|(run, id)| {
                let rank = priority_rank(run.issue.priority.as_deref());
                ((rank, run.started_at), run, id)
            })
            .min_by_key(|(order, ..)| *order)?;
        Some((run.clone(), run.scheme.step(&id)?.clone()))
    }

    /// The chat the step has, or a new one, and the analysis it is to read;
    /// `None` when jirmux quits.
    fn chat_for(&self, run: &Run, step: &PipeStep) -> Option<Result<(String, PathBuf), String>> {
        let _busy = self.pipes.enter()?;
        let found = || {
            let analysis = self.world.analysis(&run.issue.key);
            let (_, analysis) = analysis.ok_or("The task has no analysis")?;
            let there = run.steps.get(&step.id).and_then(|s| s.chat.clone());
            let chat = match there {
                Some(chat) => chat,
                None => {
                    let agent = agent_of(run, step)?;
                    self.world.start_chat(&run.issue, step, &agent)?
                }
            };
            Ok((chat, analysis))
        };
        Some(caught(found).unwrap_or_else(Err))
    }

    fn start(&self, issue: Issue, how: Begin) -> Result<(), String> {
        let key = issue.key.clone();
        safe_component(&key)?;
        let old = self.pipes.run(&key);
        if let Some(run) = &old {
            // A hand-over comes here only when the run is for another kind of task.
            if how == Begin::Prepare {
                return Err(format!("The factory has already started {key}"));
            }
            if run.approved.is_some() {
                return Err(APPROVED.into());
            }
        }
        let unasked = Begin::HandOver {
            replace_broken: false,
        };
        if how == unasked && old.is_none() && self.pipes.store.has(&key) {
            // The click may be on a card, which does not tell of it.
            return Err(format!(
                "The state of {key} cannot be read. Look at its Factory tab: To factory there begins anew"
            ));
        }
        let mut run = {
            let _busy = self.pipes.enter().ok_or(QUITTING)?;
            caught(|| {
                let analysis = self.world.analysis(&key);
                let (at, _) = analysis.ok_or(NOT_ANALYSED)?;
                let (scheme, agents) = self.world.plan(issue.kind)?;
                Ok::<_, String>(Run::new(issue, scheme, agents, at, self.world.now()))
            })??
        };
        if let Some(old) = &old {
            // A card of the old run must not approve a solution of the new one.
            run.solution_version = old.solution_version;
        }
        // Nothing follows from it: the run has done nothing yet.
        let handed = old.as_ref().is_some_and(|old| old.factory.is_some());
        if handed || matches!(how, Begin::HandOver { .. }) {
            // The user looks at the task as it is now.
            run.apply(Event::HandOver, self.world.now())?;
        }
        {
            // Asked again: `shutdown` does not wait for a slow plan for ever.
            let _busy = self.pipes.enter().ok_or(QUITTING)?;
            if old.is_none() {
                // One that is broken, or could not be seen at the start.
                let aside = self.pipes.store.set_aside(&key);
                aside.map_err(|e| format!("Cannot set the old run.json aside: {e}"))?;
            }
            self.keep(run, true);
        }
        // From here on its chats belong to nobody: what they do is not heard.
        if let Some(mut old) = old {
            let stops = old.apply(Event::Stop, 0).unwrap_or_default();
            for stop in stops {
                self.perform(&key, stop);
            }
        }
        Ok(())
    }

    fn close(&self, key: &str) -> Result<(), String> {
        let _busy = self.pipes.enter().ok_or(QUITTING)?;
        let run = self.pipes.run(key);
        let store = &self.pipes.store;
        if let Some(run) = &run {
            // The file may lag behind, or there is none yet.
            if self.unsaved(key) || !store.has(key) {
                let saved = store.save(run);
                saved.map_err(|e| format!("Cannot save the state of the task: {e}"))?;
            }
        } else if !store.has(key) {
            return Err(no_pipeline(key));
        }
        let closed = store.close(key);
        closed.map_err(|e| format!("Cannot set run.json aside: {e}"))?;
        // First forgotten: what its chats say from here on is nobody's.
        lock(&self.pipes.runs).remove(key);
        lock(&self.pipes.troubles).remove(key);
        self.changed(key);
        self.pipes.stop_review(key);
        // All of them: one that is done may have left a command running.
        for chat in run.iter().flat_map(|r| r.steps.values()) {
            if let Some(chat) = &chat.chat {
                let _ = caught(|| self.world.stop_chat(chat));
            }
        }
        Ok(())
    }

    fn analysis_done(&self, key: &str) {
        if self.pipes.run(key).is_some() {
            if let Ok(Some((at, _))) = caught(|| self.world.analysis(key)) {
                self.handle(key, Event::AnalysisRedone { at }, None);
            }
            return;
        }
        // What to do with a run that could not be loaded is for the user to say,
        // and one they have closed they do not want.
        let store = &self.pipes.store;
        if store.has(key) || store.closed(key) || !self.world.config().auto {
            return;
        }
        let board = self.board.iter().flatten();
        let issue = board.into_iter().find(|i| i.key == key);
        if let Some(issue) = issue.filter(|i| !i.is_done()) {
            // Nobody asked: why it cannot start is told where the user would
            // start it.
            let _ = self.start(issue.clone(), Begin::Prepare);
        }
    }

    fn observe(&mut self, board: Vec<Issue>) {
        let last = self.board.replace(board);
        let on = |board: &[Issue], key: &str| board.iter().any(|i| i.key == key);
        for run in self.pipes.all() {
            let key = &run.issue.key;
            let board = self.board.iter().flatten();
            if let Some(issue) = board.into_iter().find(|i| i.key == *key) {
                self.edit(key, |run| run.issue = issue.clone());
            } else if !run.is_ready() && last.as_ref().is_none_or(|l| on(l, key)) {
                // Only when it leaves: the user may let it go on after that.
                self.handle(key, Event::LeftBoard, None);
            }
        }
    }

    fn tick(&self) {
        for run in self.pipes.all() {
            self.handle(&run.issue.key, Event::Tick, None);
        }
        for run in self.pipes.all() {
            for (id, s) in &run.steps {
                let Some(chat) = s.chat.as_ref().filter(|_| s.state == PipeState::Working) else {
                    continue;
                };
                let quiet = {
                    let Some(_busy) = self.pipes.enter() else {
                        return;
                    };
                    caught(|| self.world.quiet_for(chat)).ok().flatten()
                };
                let step = id.clone();
                let silent = quiet.is_some_and(|quiet| {
                    let limit = match quiet.beside_work {
                        true => SILENT_BESIDE_WORK,
                        false => SILENT,
                    };
                    quiet.time >= limit
                });
                let event = match silent {
                    true if !s.live.silent => Event::Silent { step },
                    false if s.live.silent => Event::Heard { step },
                    _ => continue,
                };
                self.handle(&run.issue.key, event, None);
            }
        }
    }
}

/// The agent of a step, with no more access than the step gives it.
fn agent_of(run: &Run, step: &PipeStep) -> Result<Agent, String> {
    let PipeKind::Agent { agent: id, .. } = &step.kind else {
        return Err(format!("The step `{}` has no agent", step.id));
    };
    let agent = run.scheme.agent_of(&step.id, &run.agents);
    let access = run.scheme.access_of(&step.id, &run.agents);
    match (agent, access) {
        (Some(agent), Some(access)) => Ok(Agent {
            access,
            ..agent.clone()
        }),
        _ => Err(format!("There is no agent `{id}`")),
    }
}

fn no_pipeline(key: &str) -> String {
    format!("{key} is not in the factory")
}

/// The worktrees of `wanted`: those the run has as they are, the others by the
/// user's choices.
fn places_for(
    run: &Run,
    wanted: &[WantedRepo],
    choices: &[PlaceChoice],
    root: Option<&Path>,
    worktrees_root: &Path,
) -> Result<Vec<Place>, CmdError> {
    let mut there = run.places.clone();
    there.retain(|p| wanted.iter().any(|w| w.name == p.repo));
    if choices
        .iter()
        .any(|c| there.iter().any(|p| p.repo == c.repo))
    {
        // Approved since the card was opened.
        return Err(CmdError::plan_changed());
    }
    let missing = places::missing(wanted, &there);
    let key = &run.issue.key;
    let made = places::make(&missing, choices, root, key, worktrees_root)?;
    Ok([there, made].concat())
}

/// The repositories with uncommitted changes. One that cannot be read is an
/// error, never clean.
fn uncommitted(places: &[Place]) -> Result<Vec<String>, String> {
    let mut dirty = Vec::new();
    for place in places {
        let files = pulls::uncommitted(&place.path).map_err(|e| format!("{}: {e}", place.repo))?;
        if files > 0 {
            dirty.push(place.repo.clone());
        }
    }
    Ok(dirty)
}

/// What of the task's commits changes stored data.
fn touched(places: &[Place]) -> Result<Vec<Touched>, String> {
    let mut all = Vec::new();
    for Place { repo, path, start } in places {
        let patch = review::patch_since(path, start).map_err(|e| format!("{repo}: {e}"))?;
        all.extend(stored::in_diff(repo, &patch));
    }
    Ok(all)
}

/// The commits there are now; when nobody has looked at them for stored data, also
/// what they change.
fn come_beside(run: &Run) -> Result<Event, String> {
    let commits = commits(&run.places)?;
    let touched = match run.factory.is_some() && commits != run.scanned {
        true => touched(&run.places),
        false => Ok(Vec::new()),
    };
    Ok(Event::Commits(commits, touched))
}

/// What each of them has checked out.
fn commits(places: &[Place]) -> Result<Commits, String> {
    let read = |place: &Place| {
        let at = commit_of(place);
        let at = at.ok_or_else(|| format!("{}: its commit cannot be read", place.repo))?;
        Ok((place.repo.clone(), at))
    };
    places.iter().map(read).collect()
}

fn commit_of(place: &Place) -> Option<String> {
    git::line(&place.path, &["rev-parse", "HEAD"])
}

/// The repositories of a ready run whose commits are not those that were checked.
pub(super) fn moved(run: &Run) -> Vec<String> {
    if !run.is_ready() || !run.has_checks() {
        return Vec::new();
    }
    // The user may have removed a worktree they need no more.
    let moved = run.places.iter().filter(|place| {
        let (now, checked) = (commit_of(place), run.commits.get(&place.repo));
        now.is_some() && checked.is_some() && now.as_ref() != checked
    });
    moved.map(|place| place.repo.clone()).collect()
}

/// What the review of the run has to look at: the commits since the last one, or
/// all of them when there was none, or it was of a history that is gone.
fn job_of(run: &Run, place: &Place, to: &str) -> Job {
    let Place { repo, path, start } = place;
    let last = run.book.reviewed.get(repo).filter(|at| {
        // What git cannot tell is not left out.
        !run.book.whole && git::is_ancestor(path, at, to)
    });
    let from = last.unwrap_or(start).clone();
    Job {
        repo: repo.clone(),
        tree: path.clone(),
        goal: prompts::review_goal(run),
        scope: prompts::review_scope(run, place, &from, to),
        whole: last.is_none(),
        from,
        to: to.into(),
    }
}

/// One repository after another. A result holds only for commits that stayed.
fn review_all(
    run: &Run,
    review: impl Fn(&Job) -> Result<Report, Failure>,
) -> Result<Reviewed, Failure> {
    let look = || commits(&run.places).map_err(Failure::Other);
    let commits = look()?;
    let mut reports = Vec::new();
    for place in &run.places {
        let job = job_of(run, place, &commits[&place.repo]);
        reports.push(match job.from == job.to {
            true => Report {
                repo: job.repo,
                from: job.from,
                to: job.to,
                ..Report::default()
            },
            false => review(&job)?,
        });
    }
    if look()? != commits {
        return Err(Failure::Other("New commits came while it worked".into()));
    }
    Ok(Reviewed { reports, commits })
}

/// The smaller, the sooner.
pub(super) fn priority_rank(priority: Option<&str>) -> u8 {
    match priority.unwrap_or_default().to_lowercase().as_str() {
        "blocker" => 0,
        "highest" | "critical" => 1,
        "high" | "major" => 2,
        "low" | "minor" => 4,
        "lowest" | "trivial" => 5,
        _ => 3,
    }
}

/// A panic becomes an error, so that it stays with the task it is about. Not in
/// a release build, where it ends the app (`panic = "abort"`).
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|panic| {
        let said = panic.downcast_ref::<String>().map(String::as_str);
        let said = said.or_else(|| panic.downcast_ref::<&str>().copied());
        format!("Internal error: {}", said.unwrap_or("unknown"))
    })
}

#[cfg(test)]
mod tests {
    use crate::chat::manager::Ran;
    use std::collections::HashSet;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Weak;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};

    use super::*;
    use crate::pipeline::agents::{Access, AgentStore};
    use crate::pipeline::engine::PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};
    use crate::pipeline::engine::Why;
    use crate::pipeline::findings::tests::finding;
    use crate::pipeline::findings::{Finding, Severity};
    use crate::pipeline::places::PlaceState;
    use crate::pipeline::scheme::ResultKind;
    use crate::testing::{git, script};
    use crate::worktree;

    const QUESTION: &str = "Which of the two?";
    const SOLUTION: &str = "```jirmux-result\n{\"text\": \"One\", \"repos\": [{\"name\": \"api\"}], \"decisions\": []}\n```";
    const CODE: &str =
        "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";
    const NEEDS: &str =
        "```jirmux-result\n{\"needs_repos\": [{\"name\": \"web\", \"why\": \"the form\"}]}\n```";

    /// What tells that a call began, and what lets it go on.
    type Hold = (Sender<()>, Receiver<()>);

    /// Chats are called `<KEY>-<step>-<number>`. Like the real one, it tells of
    /// a turn from within `send` and `stop_chat`.
    #[derive(Default)]
    struct Fake {
        pipes: Mutex<Weak<Pipelines>>,
        config: Mutex<PipelineConfig>,
        plan: Mutex<Option<String>>,
        /// Else the default one.
        scheme: Mutex<Option<Scheme>>,
        analyses: Mutex<HashMap<String, i64>>,
        clock: AtomicI64,
        starts: Mutex<Vec<(String, Access)>>,
        sends: Mutex<Vec<(String, String)>>,
        stops: Mutex<Vec<String>>,
        /// A stopped turn goes on until the test ends it.
        slow_stop: AtomicBool,
        news: Mutex<Vec<(String, News, String)>>,
        turns: Mutex<HashSet<String>>,
        /// How many have ended.
        ended: Mutex<HashMap<String, u64>>,
        /// What the turn that runs will have read.
        unread: Mutex<HashMap<String, Vec<String>>>,
        quiet: Mutex<HashMap<String, Quiet>>,
        unheard: Mutex<Vec<(String, bool)>>,
        /// How `send` to a chat of this task fails.
        fails: Mutex<HashMap<String, &'static str>>,
        /// How many messages from now on are lost, as their process is dying: taken
        /// and never read. Outside a turn an end tells it (`died`).
        lost: AtomicI64,
        no_chats: AtomicBool,
        /// A whole turn comes before `start_chat` returns.
        eager: AtomicBool,
        crash: AtomicBool,
        /// `send` says that it began, and waits.
        hold: Mutex<Option<Hold>>,
        hold_plan: Mutex<Option<Hold>>,
        /// What comes of making worktrees; without it, a panic.
        made: Mutex<Option<Result<Vec<Place>, super::Hold>>>,
        hold_places: Mutex<Option<Hold>>,
        /// The reviews begun, with their tasks.
        reviews: Mutex<Vec<(String, Job)>>,
        /// How the next ones end; then with nothing found.
        reviewed: Mutex<VecDeque<Result<Vec<Finding>, Failure>>>,
        /// A review goes on until it is stopped, and for a while after that.
        long_review: AtomicBool,
        stopped_reviews: AtomicI64,
        let_go: AtomicBool,
    }

    impl Fake {
        fn tell(&self, chat: &str, event: Event) {
            if let Some(pipes) = lock(&self.pipes).upgrade() {
                pipes.chat_event(chat, event);
            }
        }

        /// The one that runs, or the next one.
        fn turn(&self, chat: &str) -> u64 {
            lock(&self.ended).get(chat).copied().unwrap_or(0) + 1
        }

        fn begin_turn(&self, chat: &str) {
            if lock(&self.turns).insert(chat.into()) {
                let turn = self.turn(chat);
                self.tell(
                    chat,
                    Event::TurnStarted {
                        chat: chat.into(),
                        turn,
                    },
                );
            }
        }

        fn end_turn(&self, chat: &str, text: &str, stopped: bool) {
            self.over(chat, text, None, stopped);
        }

        fn wait(&self, hold: &Mutex<Option<Hold>>) {
            let hold = lock(hold).take();
            if let Some((began, go)) = hold {
                began.send(()).unwrap();
                go.recv().unwrap();
                self.let_go.store(true, SeqCst);
            }
        }

        fn over(&self, chat: &str, text: &str, error: Option<ChatError>, stopped: bool) {
            assert!(lock(&self.turns).contains(chat), "{chat} is in no turn");
            let end = TurnEnd {
                error,
                stopped,
                ..TurnEnd::saying(chat, text)
            };
            self.end_with(end);
        }

        /// Its last answer has read all that was sent.
        fn end_with(&self, mut end: TurnEnd) {
            let chat = end.chat.clone();
            lock(&self.turns).remove(&chat);
            end.turn = self.turn(&chat);
            end.answers[0].read = lock(&self.unread).remove(&chat).unwrap_or_default();
            *lock(&self.ended).entry(chat.clone()).or_default() += 1;
            self.tell(&chat, Event::TurnEnded(end));
        }
    }

    impl World for Fake {
        fn config(&self) -> PipelineConfig {
            lock(&self.config).clone()
        }

        fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
            self.wait(&self.hold_plan);
            if let Some(e) = lock(&self.plan).clone() {
                return Err(e);
            }
            let agents = AgentStore::new("/nowhere".into()).list().unwrap();
            let scheme = lock(&self.scheme).clone();
            let scheme = match kind.ends_in_research() {
                true => Scheme::analytics(),
                false => scheme.unwrap_or_else(Scheme::plain),
            };
            Ok((scheme, agents.into_iter().map(|e| e.agent).collect()))
        }

        fn analysis(&self, key: &str) -> Option<(i64, PathBuf)> {
            let at = *lock(&self.analyses).get(key)?;
            Some((at, format!("/a/{key}.md").into()))
        }

        fn start_chat(
            &self,
            issue: &Issue,
            step: &PipeStep,
            agent: &Agent,
        ) -> Result<String, String> {
            if self.no_chats.load(SeqCst) {
                return Err("No chats today".into());
            }
            let mut starts = lock(&self.starts);
            let chat = format!("{}-{}-{}", issue.key, step.id, starts.len());
            starts.push((chat.clone(), agent.access));
            if self.eager.load(SeqCst) {
                self.begin_turn(&chat);
                self.end_turn(&chat, SOLUTION, false);
            }
            Ok(chat)
        }

        fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError> {
            lock(&self.sends).push((chat.into(), text.into()));
            self.wait(&self.hold);
            let turn = self.turn(chat);
            let died = ChatError::new("died", "it died");
            let lost = Taken {
                message: "lost".into(),
                turn,
            };
            if self.lost.fetch_sub(1, SeqCst) > 0 {
                // In a turn, the chat may still end it well.
                if !lock(&self.turns).contains(chat) {
                    self.begin_turn(chat);
                    self.over(chat, "", Some(died), false);
                }
                return Ok(lost);
            }
            match lock(&self.fails).get(&issue.key) {
                Some(&"panic") => panic!("send"),
                // Only in a turn, whose end the chat tells by itself.
                Some(&"died") => {
                    self.over(chat, "", Some(died), false);
                    return Ok(lost);
                }
                Some(code) => return Err(ChatError::new(code, format!("it {code}"))),
                None => {}
            }
            let mut unread = lock(&self.unread);
            let unread = unread.entry(chat.into()).or_default();
            let message = format!("{chat}-{turn}-{}", unread.len());
            unread.push(message.clone());
            if !self.eager.load(SeqCst) {
                self.begin_turn(chat);
            }
            Ok(Taken { message, turn })
        }

        fn stop_chat(&self, chat: &str) -> u64 {
            lock(&self.stops).push(chat.into());
            let turn = self.turn(chat);
            let runs = lock(&self.turns).contains(chat);
            if runs && !self.slow_stop.load(SeqCst) {
                self.end_turn(chat, "", true);
            }
            if runs { turn } else { turn - 1 }
        }

        fn unheard(&self, chat: &str, failed: bool) {
            lock(&self.unheard).push((chat.into(), failed));
        }

        fn quiet_for(&self, chat: &str) -> Option<Quiet> {
            lock(&self.quiet).get(chat).copied()
        }

        fn make_places(
            &self,
            _key: &str,
            wanted: &[WantedRepo],
        ) -> Result<Vec<Place>, super::Hold> {
            self.wait(&self.hold_places);
            assert_eq!(wanted[0].name, "api");
            lock(&self.made).clone().expect("git broke")
        }

        fn review(
            &self,
            key: &str,
            job: &Job,
            cancel: &Cancel,
            on_stage: &dyn Fn(&str),
        ) -> Result<Report, Failure> {
            on_stage("find");
            lock(&self.reviews).push((key.into(), job.clone()));
            while self.long_review.load(SeqCst) {
                if cancel.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(100));
                    self.stopped_reviews.fetch_add(1, SeqCst);
                    return Err(Failure::Stopped);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let found = lock(&self.reviewed).pop_front();
            Ok(Report {
                repo: job.repo.clone(),
                from: job.from.clone(),
                to: job.to.clone(),
                findings: found.unwrap_or_else(|| Ok(Vec::new()))?,
                ..Report::default()
            })
        }

        fn changed(&self, _key: &str) {}

        fn notify(&self, issue: &Issue, news: News, step: &str) {
            lock(&self.news).push((issue.key.clone(), news, step.into()));
        }

        fn now(&self) -> i64 {
            assert!(!self.crash.load(SeqCst), "the clock broke");
            self.clock.load(SeqCst)
        }
    }

    struct Fixture {
        tmp: tempfile::TempDir,
        world: Arc<Fake>,
        pipes: Arc<Pipelines>,
    }

    fn issue(key: &str, priority: Option<&str>) -> Issue {
        Issue {
            key: key.into(),
            summary: format!("Do {key}"),
            status_category: "new".into(),
            priority: priority.map(String::from),
            ..Issue::default()
        }
    }

    impl Fixture {
        /// Not started up yet.
        fn new() -> Fixture {
            Fixture::with_tick(TICK)
        }

        fn with_tick(tick: Duration) -> Fixture {
            let tmp = tempfile::tempdir().unwrap();
            let store = RunStore::new(tmp.path().join("pipeline"));
            let pipes = Pipelines::with_tick(store, tick);
            let world = Arc::new(Fake::default());
            *lock(&world.pipes) = Arc::downgrade(&pipes);
            world.clock.store(1000, SeqCst);
            Fixture { tmp, world, pipes }
        }

        fn started() -> Fixture {
            let f = Fixture::new();
            f.pipes.startup(f.world.clone());
            f
        }

        /// Quits, and starts over the same files.
        fn restart(&mut self) {
            self.pipes.shutdown();
            lock(&self.world.turns).clear();
            self.pipes = Pipelines::new(RunStore::new(self.tmp.path().join("pipeline")));
            *lock(&self.world.pipes) = Arc::downgrade(&self.pipes);
            self.pipes.startup(self.world.clone());
            self.settle();
        }

        /// Until all that was posted, and what it led to, is done. The worker
        /// takes one message at a time and starts at most one step after each,
        /// so every answer here means that one more was started.
        fn settle(&self) {
            for _ in 0..12 {
                self.pipes.ask("nobody", Event::Tick).unwrap_err();
            }
        }

        fn analysed(&self, key: &str) {
            lock(&self.world.analyses).insert(key.into(), 5);
        }

        /// Its first message is sent.
        fn start(&self, key: &str) -> String {
            self.analysed(key);
            self.pipes.prepare(&issue(key, None)).unwrap();
            self.settle();
            self.chat(key, "solution")
        }

        /// The same, of a task handed over.
        fn start_handed(&self, key: &str) -> String {
            self.analysed(key);
            self.pipes.hand_over(&issue(key, None), false).unwrap();
            self.settle();
            self.chat(key, "solution")
        }

        /// What is done beside the worker has come to this.
        #[track_caller]
        fn until(&self, key: &str, wanted: impl Fn(&Run) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !wanted(&self.pipes.run(key).unwrap()) {
                assert!(Instant::now() < end, "{:?}", self.pipes.run(key));
                std::thread::sleep(Duration::from_millis(2));
            }
            self.settle();
        }

        fn start_waiting(&self, key: &str) {
            self.analysed(key);
            self.pipes.prepare(&issue(key, None)).unwrap();
            self.settle();
            self.is(key, "solution", Waiting, None);
        }

        /// Its Implementer is in the first turn.
        fn code(&self, key: &str, place: &Path) -> String {
            let chat = self.start(key);
            self.end(&chat, SOLUTION);
            self.approve(key, place);
            self.chat(key, "code")
        }

        fn approve(&self, key: &str, place: &Path) {
            self.ask_approval(key, place);
            self.settle();
        }

        fn ask_approval(&self, key: &str, place: &Path) {
            let start = crate::git::line(place, &["rev-parse", "HEAD"]);
            self.ask_approval_from(key, place, start.as_deref().unwrap_or("abc"));
        }

        fn ask_approval_from(&self, key: &str, place: &Path, start: &str) {
            let places = vec![Place {
                repo: "api".into(),
                path: place.into(),
                start: start.into(),
            }];
            let version = self.pipes.run(key).unwrap().solution_version;
            let approved = Event::Approved {
                version,
                places,
                picks: Vec::new(),
            };
            self.pipes.ask(key, approved).unwrap();
        }

        fn end(&self, chat: &str, text: &str) {
            self.world.end_turn(chat, text, false);
            self.settle();
        }

        fn step(&self, key: &str, step: &str) -> StepRun {
            self.pipes.run(key).unwrap().steps[step].clone()
        }

        fn chat(&self, key: &str, step: &str) -> String {
            self.step(key, step).chat.unwrap()
        }

        #[track_caller]
        fn is(&self, key: &str, step: &str, state: PipeState, why: Option<Why>) {
            let s = self.step(key, step);
            assert_eq!((s.state, s.why), (state, why), "{key} {step}");
        }

        fn tick(&self) {
            self.pipes.tell(Message::Tick);
            self.settle();
        }

        fn sent(&self) -> Vec<(String, String)> {
            std::mem::take(&mut *lock(&self.world.sends))
        }

        fn news(&self) -> Vec<(String, News, String)> {
            std::mem::take(&mut *lock(&self.world.news))
        }

        fn started_chats(&self) -> Vec<String> {
            let starts = lock(&self.world.starts);
            starts.iter().map(|(chat, _)| chat.clone()).collect()
        }

        fn saved(&self, key: &str) -> Run {
            let store = RunStore::new(self.tmp.path().join("pipeline"));
            let mut runs = store.load_all().into_iter();
            runs.find(|(k, _)| k == key).unwrap().1.unwrap()
        }
    }

    /// The next call waits: what tells that it began, and lets it go on.
    fn hold(slot: &Mutex<Option<Hold>>) -> (Receiver<()>, Sender<()>) {
        let (began, has_begun) = mpsc::channel();
        let (go, may_go) = mpsc::channel();
        *lock(slot) = Some((began, may_go));
        (has_begun, go)
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.pipes.shutdown();
        }
    }

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "master"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    }

    fn told(key: &str, news: News, step: &str) -> (String, News, String) {
        (key.into(), news, step.into())
    }

    fn failed(message: &str) -> Option<Why> {
        let message = message.into();
        Some(Why::Failed { message })
    }

    #[test]
    fn from_analysis_to_ready() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        f.analysed("K-1");
        f.pipes.observe(&[issue("K-1", None)]);
        f.pipes.analysis_done("K-1");
        f.settle();
        let chat = f.chat("K-1", "solution");
        assert_eq!(*lock(&f.world.starts), [(chat.clone(), Access::Read)]);
        let sent = f.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, chat);
        for part in ["K-1: Do K-1", "Propose a solution.", "/a/K-1.md"] {
            assert!(sent[0].1.contains(part), "{}", sent[0].1);
        }
        f.end(&chat, SOLUTION);
        // Nobody has asked for it yet.
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(f.news(), []);
        f.approve("K-1", &api);
        let code = f.chat("K-1", "code");
        assert_ne!(code, chat);
        assert_eq!(lock(&f.world.starts)[1], (code.clone(), Access::Edit));
        let sent = f.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1.contains(&api.display().to_string()));
        f.end(&code, CODE);
        assert_eq!(f.news(), [told("K-1", News::Ready, "ready")]);
        let run = f.pipes.run("K-1").unwrap();
        assert!(run.is_ready() && !run.seen);
        f.pipes.seen("K-1");
        f.settle();
        assert!(f.pipes.run("K-1").unwrap().seen);
        assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
        assert_eq!(f.sent(), []);
    }

    #[test]
    fn the_tests_are_checked_on_what_is_committed() {
        let f = Fixture::started();
        *lock(&f.world.scheme) = Some(Scheme::without_review());
        let api = f.tmp.path().join("api");
        repo(&api);
        let commit = || git(&api, &["commit", "-q", "--allow-empty", "-m", "more"]);
        let head = || git(&api, &["rev-parse", "HEAD"]).trim().to_string();
        let commits = || f.pipes.run("K-1").unwrap().commits["api"].clone();
        let chat = f.start("K-1");
        f.end(&chat, SOLUTION);
        f.approve("K-1", &api);
        // Side by side, in one task.
        let (plan, code) = (f.chat("K-1", "test-plan"), f.chat("K-1", "code"));
        assert!(lock(&f.world.starts).contains(&(plan.clone(), Access::Read)));
        f.sent();
        let points = r#"{"points": [{"repo": "api", "check": "Empty is refused"}]}"#;
        f.end(&plan, &format!("```jirmux-result\n{points}\n```"));
        let sent = f.sent();
        assert_eq!((sent.len(), &sent[0].0), (1, &code));
        assert!(sent[0].1.contains("Empty is refused"));
        commit();
        f.end(&code, CODE);
        assert_eq!(commits(), head());
        let check = f.chat("K-1", "test-check");
        assert!(lock(&f.world.starts).contains(&(check.clone(), Access::Commands)));

        let verdict = r#"{"points": [{"id": 1, "verdict": "passed", "test": "TestEmpty"}]}"#;
        let ends = || {
            let mut end = TurnEnd::saying(&check, &format!("```jirmux-result\n{verdict}\n```"));
            end.answers[0].ran = vec![Ran {
                command: format!("cd {} && go test ./...", api.display()),
                ok: true,
            }];
            f.world.end_with(end);
            f.settle();
        };
        // The user commits while the tests run.
        commit();
        ends();
        f.is(
            "K-1",
            "test-check",
            NeedsYou,
            failed("New commits came while it worked, in: api"),
        );
        // And once more before they are run again.
        commit();
        let step = "test-check".to_string();
        f.pipes.ask("K-1", Event::Retry { step }).unwrap();
        f.settle();
        assert_eq!(commits(), head());
        ends();
        assert!(f.pipes.run("K-1").unwrap().is_ready());
        assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
    }

    const RESEARCH: &str = "```jirmux-result\n{\"text\": \"Now\", \"summary\": \"S\"}\n```";

    fn analytics(key: &str) -> Issue {
        Issue {
            kind: TaskKind::Analytics,
            ..issue(key, None)
        }
    }

    #[test]
    fn an_analytics_task_ends_in_its_research() {
        let f = Fixture::started();
        f.analysed("K-1");
        f.pipes.observe(&[analytics("K-1")]);
        f.pipes.analysis_done("K-1");
        f.settle();
        f.is("K-1", "research", Working, None);
        let chat = f.chat("K-1", "research");
        f.world.begin_turn(&chat);
        f.world.end_turn(&chat, RESEARCH, false);
        f.settle();
        let version = f.pipes.run("K-1").unwrap().solution_version;
        let accept = Event::ResearchAccepted { version };
        f.pipes.ask("K-1", accept).unwrap();
        assert!(f.pipes.run("K-1").unwrap().is_ready());
        // Nothing was built on it.
        f.pipes.start_over(&analytics("K-1")).unwrap();
        f.settle();
        f.is("K-1", "research", Working, None);
        let run = f.pipes.run("K-1").unwrap();
        assert!(run.factory.is_some() && run.solution_version == version);
    }

    #[test]
    fn a_prepared_solution_of_an_analytics_task_gives_way() {
        let f = Fixture::started();
        let old = f.start("K-1");
        f.world.begin_turn(&old);
        f.world.end_turn(&old, SOLUTION, false);
        f.settle();
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        // The board on the screen may be newer than the one seen last.
        f.pipes.hand_over(&analytics("K-1"), false).unwrap();
        f.settle();
        f.is("K-1", "research", Working, None);
        let run = f.pipes.run("K-1").unwrap();
        assert!(run.factory.is_some() && run.research_step().is_some());
        assert_eq!(run.issue.kind, TaskKind::Analytics);
        // Once it is the right one, a click only hands it over.
        let chat = f.chat("K-1", "research");
        f.pipes.hand_over(&analytics("K-1"), false).unwrap();
        f.settle();
        assert_eq!(f.chat("K-1", "research"), chat);
    }

    #[test]
    fn nothing_starts_by_itself_when_off_done_or_unknown() {
        let f = Fixture::started();
        let done = Issue {
            status_category: "done".into(),
            ..issue("K-2", None)
        };
        for key in ["K-1", "K-2", "K-3"] {
            f.analysed(key);
        }
        // No board was seen yet.
        f.pipes.analysis_done("K-1");
        f.settle();
        f.pipes.observe(&[issue("K-1", None), done]);
        lock(&f.world.config).auto = false;
        f.pipes.analysis_done("K-1");
        f.settle();
        lock(&f.world.config).auto = true;
        for key in ["K-2", "K-3"] {
            f.pipes.analysis_done(key);
        }
        f.settle();
        assert_eq!(f.pipes.all(), []);
        f.pipes.analysis_done("K-1");
        f.settle();
        f.is("K-1", "solution", Working, None);
    }

    #[test]
    fn limits_and_priority() {
        let f = Fixture::started();
        lock(&f.world.config).architects = 1;
        let first = f.start("K-0");
        for (key, priority) in [("K-1", Some("Low")), ("K-2", Some("High")), ("K-3", None)] {
            f.analysed(key);
            f.pipes.prepare(&issue(key, priority)).unwrap();
        }
        f.settle();
        assert_eq!(f.started_chats(), ["K-0-solution-0"]);
        // One that waits for the user takes no place, whatever it waits for.
        f.end(&first, SOLUTION);
        f.end("K-2-solution-1", QUESTION);
        f.end("K-3-solution-2", SOLUTION);
        let order = ["K-0", "K-2", "K-3", "K-1"].into_iter().enumerate();
        let order: Vec<_> = order.map(|(i, k)| format!("{k}-solution-{i}")).collect();
        assert_eq!(f.started_chats(), order);
        // The user's answer is never refused, but takes the place.
        f.world.begin_turn("K-2-solution-1");
        f.settle();
        f.is("K-2", "solution", Working, None);
        f.end("K-1-solution-3", SOLUTION);
        f.start_waiting("K-4");
        f.end("K-2-solution-1", SOLUTION);
        f.is("K-4", "solution", Working, None);
    }

    #[test]
    fn those_past_the_approval_have_their_own_limit() {
        let f = Fixture::started();
        *lock(&f.world.config) = PipelineConfig {
            tasks: 1,
            architects: 1,
            ..PipelineConfig::default()
        };
        let place = f.tmp.path();
        let code = f.code("K-1", place);
        let second = f.start("K-2");
        f.end(&second, SOLUTION);
        f.approve("K-2", place);
        f.is("K-2", "code", Waiting, None);
        f.end(&code, NEEDS);
        f.is("K-2", "code", Working, None);
    }

    #[test]
    fn a_task_takes_one_place_for_all_its_steps() {
        let f = Fixture::started();
        lock(&f.world.config).tasks = 1;
        let mut scheme = Scheme::plain();
        for id in ["check", "check2"] {
            let mut step = scheme.step("solution").unwrap().clone();
            (step.id, step.after) = (id.into(), vec!["code".into()]);
            if let PipeKind::Agent { result, .. } = &mut step.kind {
                *result = ResultKind::Text;
            }
            scheme.steps.push(step);
        }
        let ready = scheme.steps.iter_mut().find(|s| s.id == "ready").unwrap();
        ready.after = vec!["check".into(), "check2".into()];
        *lock(&f.world.scheme) = Some(scheme);
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = f.code("K-1", &api);
        f.end(&code, CODE);
        f.is("K-1", "check", Working, None);
        f.is("K-1", "check2", Working, None);
        f.news();
        // The news is about the step that made it.
        for id in ["check", "check2"] {
            f.end(&f.chat("K-1", id), QUESTION);
            assert_eq!(f.news(), [told("K-1", News::NeedsYou, id)]);
        }
    }

    #[test]
    fn of_equal_ones_the_first_goes_first() {
        let f = Fixture::started();
        lock(&f.world.config).architects = 1;
        let first = f.start("K-0");
        for (key, at) in [("K-2", 2000), ("K-1", 3000)] {
            f.world.clock.store(at, SeqCst);
            f.start_waiting(key);
        }
        f.end(&first, SOLUTION);
        f.is("K-2", "solution", Working, None);
        f.is("K-1", "solution", Waiting, None);
    }

    #[test]
    fn a_usage_limit_holds_everyone_until_it_resets() {
        let f = Fixture::started();
        lock(&f.world.fails).insert("K-1".into(), "limit");
        f.start("K-1");
        let until = 1000 + 1800;
        let why = Some(Why::Limit { until, of: None });
        f.is("K-1", "solution", Interrupted, why.clone());
        f.start_waiting("K-2");
        lock(&f.world.fails).clear();
        f.world.clock.store(until - 1, SeqCst);
        f.tick();
        f.is("K-1", "solution", Interrupted, why);
        f.is("K-2", "solution", Waiting, None);
        f.world.clock.store(until, SeqCst);
        f.tick();
        f.is("K-1", "solution", Working, None);
        f.is("K-2", "solution", Working, None);
    }

    #[test]
    fn a_limit_of_one_model_holds_only_its_step() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        let error = ChatError {
            resets_at: Some(5000),
            limit: Some("seven_day_opus".into()),
            ..ChatError::new("limit", "it limit")
        };
        f.world.over(&chat, "", Some(error), false);
        f.settle();
        let why = Some(Why::Limit {
            until: 5000,
            of: Some("seven_day_opus".into()),
        });
        f.is("K-1", "solution", Interrupted, why.clone());
        f.start("K-2");
        f.is("K-2", "solution", Working, None);
        f.tick();
        f.is("K-1", "solution", Interrupted, why);
        f.world.clock.store(5000, SeqCst);
        f.tick();
        f.is("K-1", "solution", Working, None);
    }

    #[test]
    fn uncommitted_changes_are_sent_back() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = f.code("K-1", &api);
        f.sent();
        std::fs::write(api.join("new.txt"), "x").unwrap();
        f.end(&code, CODE);
        let sent = f.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1.contains("uncommitted changes in: api"));
        f.is("K-1", "code", Working, None);
        // What cannot be read is not clean.
        std::fs::remove_dir_all(api.join(".git")).unwrap();
        f.end(&code, CODE);
        let s = f.step("K-1", "code");
        assert_eq!(s.state, NeedsYou);
        let Some(Why::Failed { message }) = s.why else {
            panic!("{:?}", s.why);
        };
        assert!(message.starts_with("api: "), "{message}");
    }

    /// Handed over, and the Implementer is in the first turn, in the worktree
    /// `api` that started from `start`.
    fn handed_code(f: &Fixture, api: &Path, start: &str) -> String {
        f.may_make_from(api, start);
        let chat = f.start_handed("K-1");
        f.end(&chat, SOLUTION);
        f.until("K-1", |run| run.steps["code"].state == Working);
        f.chat("K-1", "code")
    }

    #[test]
    fn the_changes_are_read_from_the_start_of_the_worktree() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let commit = |file: &str| {
            let path = api.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x\n").unwrap();
            git(&api, &["add", "."]);
            git(&api, &["commit", "-q", "-m", file]);
        };
        // The user's settings change nothing.
        git(&api, &["config", "diff.noprefix", "true"]);
        git(&api, &["config", "diff.external", "false"]);
        git(&api, &["config", "color.diff", "always"]);
        commit("migrations/old.sql");
        let start = git(&api, &["rev-parse", "HEAD"]);
        let code = handed_code(&f, &api, start.trim());
        commit("migrations/новая.sql");
        commit("a.go");
        f.end(&code, CODE);
        let Some(Why::StoredData { files }) = f.step("K-1", "code").why else {
            panic!("{:?}", f.step("K-1", "code"));
        };
        let files: Vec<_> = files.into_iter().map(|t| (t.repo, t.file)).collect();
        assert_eq!(files, [("api".into(), "migrations/новая.sql".into())]);
    }

    #[test]
    fn a_diff_that_cannot_be_read_needs_the_user() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = handed_code(&f, &api, &"1".repeat(40));
        f.end(&code, CODE);
        let s = f.step("K-1", "code");
        let Some(Why::Failed { message }) = s.why else {
            panic!("{:?}", s.why);
        };
        assert!(message.starts_with("api: "), "{message}");
    }

    #[test]
    fn new_files_count_whatever_the_user_set() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        git(&api, &["config", "status.showUntrackedFiles", "no"]);
        let code = f.code("K-1", &api);
        std::fs::write(api.join("new.txt"), "x").unwrap();
        f.end(&code, CODE);
        f.is("K-1", "code", Working, None);
    }

    #[test]
    fn the_worker_ticks_by_itself() {
        let f = Fixture::with_tick(Duration::from_millis(1));
        f.pipes.startup(f.world.clone());
        lock(&f.world.fails).insert("K-1".into(), "limit");
        f.start("K-1");
        lock(&f.world.fails).clear();
        let (began, go) = hold(&f.world.hold);
        f.world.clock.store(1000 + 1800, SeqCst);
        // Nothing is posted: only a tick can have it sent again.
        began.recv_timeout(Duration::from_secs(10)).unwrap();
        go.send(()).unwrap();
        f.settle();
        f.is("K-1", "solution", Working, None);
    }

    #[test]
    fn a_restart_resumes() {
        let mut f = Fixture::started();
        f.code("K-1", &f.tmp.path().join("api"));
        let chat = f.start("K-2");
        f.end(&chat, QUESTION);
        f.world.begin_turn(&chat);
        f.settle();
        let first = f.start("K-3");
        f.sent();
        let started = f.started_chats();
        f.restart();
        f.is("K-1", "solution", Done, None);
        f.is("K-1", "code", Interrupted, Some(Why::Restarted));
        let mut sent = f.sent();
        sent.sort();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], (chat, prompts::go_on()));
        // Its task may not have been read.
        assert_eq!(sent[1].0, first);
        assert!(sent[1].1.contains("Propose a solution."));
        assert_eq!(f.started_chats(), started);
    }

    #[test]
    fn a_deleted_chat_can_be_replaced() {
        let f = Fixture::started();
        let chat = f.start_handed("K-1");
        f.end(&chat, QUESTION);
        f.sent();
        f.news();
        let retry = || Event::Retry {
            step: "solution".into(),
        };
        lock(&f.world.fails).insert("K-1".into(), "gone");
        f.pipes.ask("K-1", retry()).unwrap();
        f.settle();
        f.is("K-1", "solution", NeedsYou, Some(Why::ChatDeleted));
        // Nobody has deleted it here.
        assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
        lock(&f.world.fails).clear();
        f.sent();
        f.pipes.ask("K-1", retry()).unwrap();
        f.settle();
        let new = f.chat("K-1", "solution");
        assert_ne!(new, chat);
        let sent = f.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, new);
        assert!(sent[0].1.contains("Propose a solution."));
    }

    #[test]
    fn a_message_that_cannot_be_sent_does_not_hang_the_step() {
        for code in ["error", "panic"] {
            let f = Fixture::started();
            lock(&f.world.fails).insert("K-1".into(), code);
            f.start_handed("K-1");
            f.start("K-2");
            // Tried twice, in the same chat.
            assert_eq!(f.started_chats(), ["K-1-solution-0", "K-2-solution-1"]);
            let why = match code {
                "panic" => "Internal error: send",
                _ => "it error",
            };
            f.is("K-1", "solution", NeedsYou, failed(why));
            f.is("K-2", "solution", Working, None);
            assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
        }
    }

    #[test]
    fn a_process_that_dies_in_a_turn_ends_it_once() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.end(&chat, QUESTION);
        f.world.begin_turn(&chat);
        f.settle();
        f.sent();
        f.news();
        // The new analysis is told in the turn.
        lock(&f.world.fails).insert("K-1".into(), "died");
        lock(&f.world.analyses).insert("K-1".into(), 6);
        let (began, go) = hold(&f.world.hold);
        f.pipes.analysis_done("K-1");
        began.recv().unwrap();
        // The send that follows the end is held too: it goes well.
        let (again, go_again) = hold(&f.world.hold);
        go.send(()).unwrap();
        again.recv().unwrap();
        lock(&f.world.fails).clear();
        go_again.send(()).unwrap();
        f.settle();
        f.is("K-1", "solution", Working, None);
        let sent = f.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].1.contains(&prompts::analysis_redone(false)));
        assert_eq!(f.news(), []);
    }

    /// A turn has ended, but its chat is at work for an agent in the background.
    #[test]
    fn a_message_lost_after_a_turn_does_not_hang_the_step() {
        for (lost, state, why) in [(1, Working, None), (2, NeedsYou, failed("it died"))] {
            let f = Fixture::started();
            let chat = f.start("K-1");
            f.sent();
            f.world.lost.store(lost, SeqCst);
            f.end(&chat, "```jirmux-result\n{\n```");
            f.is("K-1", "solution", state, why);
            let sent = f.sent();
            assert_eq!(sent.len(), 2);
            assert!(sent[1].1.starts_with(&sent[0].1));
        }
    }

    /// The process has stopped reading, but its answer still arrives.
    #[test]
    fn a_message_lost_before_a_good_end_is_told_after_it() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.end(&chat, QUESTION);
        f.world.begin_turn(&chat);
        f.settle();
        f.sent();
        f.world.lost.store(1, SeqCst);
        lock(&f.world.analyses).insert("K-1".into(), 6);
        f.pipes.analysis_done("K-1");
        f.settle();
        let told = (chat.clone(), prompts::analysis_redone(false));
        assert_eq!(f.sent(), std::slice::from_ref(&told));
        f.end(&chat, SOLUTION);
        assert_eq!(f.sent(), [told]);
        f.is("K-1", "solution", Working, None);
    }

    #[test]
    fn a_chat_that_cannot_be_made_is_told() {
        let f = Fixture::started();
        f.world.no_chats.store(true, SeqCst);
        f.analysed("K-1");
        f.pipes.prepare(&issue("K-1", None)).unwrap();
        f.settle();
        f.is("K-1", "solution", NeedsYou, failed("No chats today"));
        assert_eq!(f.sent(), []);
    }

    #[test]
    fn what_a_chat_does_while_it_is_made_is_not_lost() {
        let f = Fixture::started();
        f.world.eager.store(true, SeqCst);
        f.start("K-1");
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    }

    #[test]
    fn a_step_gets_no_more_access_than_the_run_gives_it() {
        let f = Fixture::started();
        let mut scheme = Scheme::plain();
        let step = scheme.steps.iter_mut().find(|s| s.id == "solution");
        if let PipeKind::Agent { agent, access, .. } = &mut step.unwrap().kind {
            *agent = "implementer".into();
            *access = Some(Access::Read);
        }
        *lock(&f.world.scheme) = Some(scheme);
        f.start("K-1");
        assert_eq!(lock(&f.world.starts)[0].1, Access::Read);
    }

    #[test]
    fn one_ready_before_the_inbox_stays_there_when_it_is_shown() {
        let mut f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = f.code("K-1", &api);
        f.end(&code, CODE);
        f.pipes.shutdown();
        let file = f.tmp.path().join("pipeline/K-1/run.json");
        let before_the_inbox = |seen: bool| {
            let text = std::fs::read_to_string(&file).unwrap();
            let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert!(old.as_object_mut().unwrap().remove("filed").is_some());
            old["seen"] = seen.into();
            std::fs::write(&file, old.to_string()).unwrap();
        };
        before_the_inbox(false);
        f.restart();
        for _ in 0..2 {
            f.pipes.seen("K-1");
            f.settle();
            let run = f.pipes.run("K-1").unwrap();
            assert_eq!((run.seen, run.filed), (true, Some(false)));
        }
        // One that was looked at does not come back.
        f.pipes.shutdown();
        before_the_inbox(true);
        f.restart();
        assert_eq!(f.pipes.run("K-1").unwrap().filed, Some(true));
    }

    #[test]
    fn a_broken_run_is_told_and_the_rest_goes_on() {
        let mut f = Fixture::started();
        f.start("K-1");
        f.start("K-2");
        f.pipes.shutdown();
        let dir = f.tmp.path().join("pipeline/K-1");
        std::fs::write(dir.join("run.json"), "{").unwrap();
        f.restart();
        assert!(f.pipes.error("K-1").unwrap().contains("run.json"));
        assert_eq!(f.pipes.error("K-2"), None);
        f.is("K-2", "solution", Working, None);
        // Not by itself: the user may want to repair it.
        f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
        f.pipes.analysis_done("K-1");
        f.settle();
        assert_eq!(f.pipes.run("K-1"), None);
        // Nor by a hand-over, which may be a click on a card that does not tell it.
        let error = f.pipes.hand_over(&issue("K-1", None), false).unwrap_err();
        assert!(error.contains("cannot be read"), "{error}");
        assert!(dir.join("run.json").exists());
        f.pipes.hand_over(&issue("K-1", None), true).unwrap();
        f.settle();
        assert!(f.pipes.run("K-1").unwrap().factory.is_some());
        assert_eq!(f.pipes.error("K-1"), None);
        let bad = std::fs::read_to_string(dir.join("run.bad")).unwrap();
        assert_eq!(bad, "{");
        assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
    }

    #[test]
    fn a_closed_pipeline_is_over_until_the_user_starts_another() {
        let mut f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = f.code("K-1", &api);
        let architect = f.chat("K-1", "solution");
        let other = f.start("K-2");
        f.news();
        f.sent();
        f.pipes.close("K-1").unwrap();
        // Also one between turns may have left something running.
        let stops = std::mem::take(&mut *lock(&f.world.stops));
        assert!(stops.contains(&code) && stops.contains(&architect));
        assert!(!stops.contains(&other));
        let gone = |f: &Fixture| {
            f.settle();
            assert_eq!(f.pipes.run("K-1"), None);
            assert_eq!(f.pipes.error("K-1"), None);
        };
        gone(&f);
        // The user need not be told of what Close has stopped.
        assert_eq!(*lock(&f.world.unheard), []);
        // What comes late is nobody's: only the chat itself tells of it.
        f.world.begin_turn(&code);
        f.world.end_turn(&code, CODE, false);
        f.world.begin_turn(&code);
        let died = ChatError::new("died", "it died");
        f.world.over(&code, "", Some(died), false);
        f.pipes.post("K-1", Event::Continue);
        gone(&f);
        let ends = [(code.clone(), false), (code.clone(), true)];
        assert_eq!(*lock(&f.world.unheard), ends);
        let dir = f.tmp.path().join("pipeline/K-1");
        assert!(!dir.join("run.json").exists() && dir.join("run.closed").exists());
        assert!(f.sent().is_empty() && f.news().is_empty());
        assert!(f.pipes.close("K-1").is_err());

        // Nor does it start by itself, now or after a restart.
        let again = |f: &Fixture| {
            f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
            f.pipes.analysis_done("K-1");
            gone(f);
        };
        again(&f);
        f.restart();
        again(&f);
        f.start("K-1");
        f.is("K-1", "solution", Working, None);
        f.is("K-2", "solution", Working, None);
        assert!(dir.join("run.closed").exists());
    }

    #[test]
    fn a_ready_and_a_broken_pipeline_can_be_closed() {
        let mut f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let code = f.code("K-1", &api);
        f.end(&code, CODE);
        assert!(f.pipes.run("K-1").unwrap().is_ready());
        f.pipes.close("K-1").unwrap();
        assert_eq!(f.pipes.run("K-1"), None);

        f.start("K-2");
        f.pipes.shutdown();
        let dir = f.tmp.path().join("pipeline/K-2");
        std::fs::write(dir.join("run.json"), "{").unwrap();
        f.restart();
        assert!(f.pipes.error("K-2").is_some());
        f.pipes.close("K-2").unwrap();
        assert_eq!(f.pipes.error("K-2"), None);
        assert_eq!(
            std::fs::read_to_string(dir.join("run.closed")).unwrap(),
            "{"
        );
        assert!(f.pipes.close("K-3").is_err());
    }

    #[test]
    fn one_whose_worktrees_are_being_made_is_not_closed() {
        let f = Fixture::started();
        f.start("K-1");
        let claim = f.pipes.claim("K-1", Doing::Making).unwrap();
        let e = f.pipes.close("K-1").unwrap_err();
        assert_eq!(e.code, "busy");
        assert!(e.message.contains("worktrees"), "{}", e.message);
        drop(claim);
        // Nor the other way round.
        let claim = f.pipes.claim("K-1", Doing::Closing).unwrap();
        let approved = f.pipes.approve("K-1", 1, &[], &[], None, &f.trees());
        for e in [f.pipes.close("K-1"), approved] {
            let e = e.unwrap_err();
            assert_eq!(e.message, "The factory is closing K-1");
        }
        drop(claim);
        f.pipes.close("K-1").unwrap();
    }

    #[test]
    fn an_architect_in_the_queue_does_not_start_for_a_done_task() {
        let f = Fixture::started();
        lock(&f.world.config).architects = 1;
        let first = f.start("K-1");
        f.start_waiting("K-2");
        let done = Issue {
            status_category: "done".into(),
            ..issue("K-2", None)
        };
        f.pipes.observe(&[issue("K-1", None), done]);
        f.end(&first, QUESTION);
        f.is("K-2", "solution", Waiting, None);
        // It was opened again.
        f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
        f.settle();
        f.is("K-2", "solution", Working, None);
    }

    #[test]
    fn a_run_that_was_not_seen_is_not_overwritten() {
        let mut f = Fixture::started();
        f.start("K-1");
        let root = f.tmp.path().join("pipeline");
        let mode = |mode| std::fs::set_permissions(&root, Permissions::from_mode(mode)).unwrap();
        f.pipes.shutdown();
        let old = std::fs::read_to_string(root.join("K-1/run.json")).unwrap();
        mode(0o000);
        f.restart();
        f.pipes.observe(&[issue("K-1", None)]);
        f.pipes.analysis_done("K-1");
        f.settle();
        let start = || f.pipes.hand_over(&issue("K-1", None), true);
        let error = start().unwrap_err();
        mode(0o700);
        assert!(error.contains("aside"), "{error}");
        // Not by itself, as with a broken one.
        f.pipes.analysis_done("K-1");
        f.settle();
        assert_eq!(f.pipes.run("K-1"), None);
        start().unwrap();
        let bad = std::fs::read_to_string(root.join("K-1/run.bad")).unwrap();
        assert_eq!(bad, old);
    }

    #[test]
    fn silence_is_told_once() {
        let f = Fixture::started();
        let chat = f.start_handed("K-1");
        let quiet_beside = |min: u64, beside_work: bool| {
            let time = Duration::from_secs(min * 60);
            lock(&f.world.quiet).insert(chat.clone(), Quiet { time, beside_work });
            f.tick();
            f.step("K-1", "solution").live.silent
        };
        let quiet = |min: u64| quiet_beside(min, false);
        let silent = [told("K-1", News::Silent, "solution")];
        assert!(!quiet(9));
        assert!(quiet(11));
        assert_eq!(f.news(), silent);
        assert!(quiet(12));
        assert_eq!(f.news(), []);
        // It spoke, and is silent again.
        assert!(!quiet(0));
        assert!(quiet(11));
        assert_eq!(f.news(), silent);
        // Commands in the background are given longer.
        assert!(!quiet_beside(29, true));
        assert_eq!(f.news(), []);
        assert!(quiet_beside(30, true));
        assert_eq!(f.news(), silent);
        f.is("K-1", "solution", Working, None);
        f.end(&chat, QUESTION);
        assert!(!f.step("K-1", "solution").live.silent);
        assert!(!quiet(13));
    }

    #[test]
    fn background_work_counts_and_does_not_hang() {
        let f = Fixture::started();
        let chat = f.start_handed("K-1");
        f.world.end_with(TurnEnd {
            background: true,
            ..TurnEnd::saying(&chat, "I wait")
        });
        f.settle();
        f.is("K-1", "solution", Working, None);
        // It has its place in the limits.
        lock(&f.world.config).architects = 1;
        f.analysed("K-2");
        f.pipes.prepare(&issue("K-2", None)).unwrap();
        f.settle();
        f.is("K-2", "solution", Waiting, None);
        let quiet = Quiet {
            time: Duration::from_secs(660),
            beside_work: false,
        };
        lock(&f.world.quiet).insert(chat, quiet);
        f.tick();
        f.is("K-1", "solution", NeedsYou, Some(Why::Question));
        assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
    }

    #[test]
    fn leaving_the_board_pauses() {
        let f = Fixture::started();
        f.start("K-1");
        f.start("K-2");
        let newer = Issue {
            summary: "Renamed".into(),
            ..issue("K-1", Some("High"))
        };
        let board = [newer.clone(), issue("K-2", None)];
        f.pipes.observe(&board);
        f.settle();
        assert_eq!(f.pipes.run("K-1").unwrap().issue, newer);
        assert_eq!(f.saved("K-1").issue, newer);
        let paused = |key: &str| f.pipes.run(key).unwrap().paused;
        assert!(!paused("K-1") && !paused("K-2"));
        f.pipes.observe(&board[..1]);
        f.settle();
        assert!(!paused("K-1") && paused("K-2"));
        // The user lets it go on: the next board does not pause it again.
        f.pipes.ask("K-2", Event::Continue).unwrap();
        f.pipes.observe(&board[..1]);
        f.settle();
        assert!(!paused("K-2"));
    }

    #[test]
    fn a_quit_is_not_a_stop() {
        let mut f = Fixture::started();
        let code = f.code("K-1", &f.tmp.path().join("api"));
        let before = f.saved("K-1");
        f.pipes.shutdown();
        f.sent();
        f.world.end_turn(&code, "", true);
        assert_eq!(f.pipes.ask("K-1", Event::Stop), Err(QUITTING.into()));
        assert_eq!(f.saved("K-1"), before);
        assert_eq!(before.steps["code"].state, Working);
        assert_eq!(f.sent(), []);
        lock(&f.world.turns).insert(code);
        f.restart();
        f.is("K-1", "code", Interrupted, Some(Why::Restarted));
    }

    #[test]
    fn a_quit_waits_for_what_is_being_done() {
        let f = Fixture::started();
        let (began, go) = hold(&f.world.hold);
        // It fails, and would be tried again.
        lock(&f.world.fails).insert("K-1".into(), "error");
        f.analysed("K-1");
        f.analysed("K-2");
        f.pipes.prepare(&issue("K-1", None)).unwrap();
        began.recv().unwrap();
        // The worker is busy: these wait behind the message.
        let pipes = f.pipes.clone();
        let asks = std::thread::spawn(move || pipes.prepare(&issue("K-2", None)));
        f.pipes.post("K-1", Event::Pause);
        let (pipes, world) = (f.pipes.clone(), f.world.clone());
        let quits = std::thread::spawn(move || {
            pipes.shutdown();
            world.let_go.load(SeqCst)
        });
        while !f.pipes.stopped() {
            std::thread::yield_now();
        }
        assert_eq!(asks.join().unwrap(), Err(QUITTING.into()));
        let before = f.saved("K-1");
        go.send(()).unwrap();
        assert!(quits.join().unwrap());
        // Until the worker is gone too.
        while Arc::strong_count(&f.pipes) > 1 {
            std::thread::yield_now();
        }
        assert_eq!(f.sent().len(), 1);
        assert_eq!(f.pipes.run("K-2"), None);
        assert_eq!(f.saved("K-1"), before);
        assert_eq!(before.steps["solution"].state, Working);
    }

    #[test]
    fn a_quit_while_a_run_is_made_saves_nothing() {
        let f = Fixture::started();
        let (began, go) = hold(&f.world.hold_plan);
        f.analysed("K-1");
        let pipes = f.pipes.clone();
        let asks = std::thread::spawn(move || pipes.prepare(&issue("K-1", None)));
        began.recv().unwrap();
        let pipes = f.pipes.clone();
        let quits = std::thread::spawn(move || pipes.shutdown());
        while !f.pipes.stopped() {
            std::thread::yield_now();
        }
        go.send(()).unwrap();
        quits.join().unwrap();
        assert_eq!(asks.join().unwrap(), Err(QUITTING.into()));
        while Arc::strong_count(&f.pipes) > 1 {
            std::thread::yield_now();
        }
        assert_eq!(f.pipes.run("K-1"), None);
        assert!(!f.tmp.path().join("pipeline").exists());
    }

    #[test]
    fn who_asks_never_hangs() {
        let f = Fixture::new();
        f.analysed("K-1");
        let start = || f.pipes.prepare(&issue("K-1", None));
        assert_eq!(start(), Err(NOT_STARTED.into()));
        let ask = |event| f.pipes.ask("K-1", event);
        assert_eq!(ask(Event::Pause), Err(NOT_STARTED.into()));
        // What needs no answer waits for the start.
        f.pipes.observe(&[issue("K-1", None)]);
        f.pipes.analysis_done("K-1");
        f.pipes.startup(f.world.clone());
        f.settle();
        f.is("K-1", "solution", Working, None);
        f.pipes.shutdown();
        assert_eq!(start(), Err(QUITTING.into()));
        assert_eq!(ask(Event::Pause), Err(QUITTING.into()));

        // The worker has died.
        let f = Fixture::new();
        lock(&f.pipes.gate).started = true;
        drop(lock(&f.pipes.inbox).take());
        let asked = f.pipes.ask("K-1", Event::Pause);
        assert_eq!(asked, Err(WORKER_FAILED.into()));
    }

    #[test]
    fn a_panic_stays_with_its_task() {
        let f = Fixture::started();
        f.start("K-1");
        f.start("K-2");
        let before = f.pipes.run("K-1");
        f.world.crash.store(true, SeqCst);
        let error = f.pipes.ask("K-1", Event::Pause).unwrap_err();
        f.world.crash.store(false, SeqCst);
        assert!(error.contains("the clock broke"), "{error}");
        assert_eq!(f.pipes.error("K-1"), Some(error));
        assert_eq!(f.pipes.run("K-1"), before);
        f.pipes.ask("K-2", Event::Pause).unwrap();
        assert_eq!(f.pipes.error("K-2"), None);
        f.pipes.ask("K-1", Event::Pause).unwrap();
        assert_eq!(f.pipes.error("K-1"), None);
    }

    #[test]
    fn a_run_that_cannot_be_saved_goes_on() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        let dir = f.tmp.path().join("pipeline/K-1");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "in the way").unwrap();
        f.end(&chat, SOLUTION);
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        let error = f.pipes.error("K-1").unwrap();
        assert!(
            error.starts_with("Cannot save the state of the task: "),
            "{error}"
        );
        std::fs::remove_file(&dir).unwrap();
        // An event that changes nothing.
        f.tick();
        assert_eq!(f.pipes.error("K-1"), None);
        assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
    }

    #[test]
    fn an_invalid_scheme_starts_nothing() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.analysed("K-2");
        *lock(&f.world.plan) = Some("no Ready step".into());
        let start = |key, again| {
            let issue = issue(key, None);
            if again {
                f.pipes.start_over(&issue)
            } else {
                f.pipes.prepare(&issue)
            }
        };
        assert_eq!(start("K-2", false), Err("no Ready step".into()));
        let before = f.pipes.run("K-1");
        assert_eq!(start("K-1", true), Err("no Ready step".into()));
        assert_eq!(f.pipes.run("K-1"), before);
        assert_eq!(f.pipes.run("K-2"), None);
        assert_eq!(*lock(&f.world.stops), Vec::<String>::new());
        f.end(&chat, SOLUTION);
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    }

    #[test]
    fn a_run_is_replaced_only_before_its_approval() {
        let f = Fixture::started();
        let old = f.start("K-1");
        let start = |key, again| {
            let issue = issue(key, None);
            if again {
                f.pipes.start_over(&issue)
            } else {
                f.pipes.prepare(&issue)
            }
        };
        assert!(start("K-1", false).unwrap_err().contains("already started"));
        assert!(start("K-2", false).unwrap_err().contains("analysed first"));
        assert!(start("../K-1", false).unwrap_err().contains("invalid name"));
        start("K-1", true).unwrap();
        f.settle();
        // The old chat is stopped, and what it does is not heard.
        assert_eq!(*lock(&f.world.stops), std::slice::from_ref(&old));
        let new = f.chat("K-1", "solution");
        assert_ne!(new, old);
        f.is("K-1", "solution", Working, None);
        f.end(&new, SOLUTION);
        f.approve("K-1", f.tmp.path());
        assert!(start("K-1", true).unwrap_err().contains("already approved"));
    }

    /// The repositories under one root, and the click on Approve.
    impl Fixture {
        fn root(&self) -> PathBuf {
            self.tmp.path().join("root")
        }

        fn trees(&self) -> PathBuf {
            self.tmp.path().join("trees")
        }

        fn repo(&self, name: &str) -> PathBuf {
            let dir = self.root().join(name);
            repo(&dir);
            dir
        }

        /// What a user who agrees to everything sends.
        fn choices(&self, key: &str, repos: &[&str]) -> Vec<PlaceChoice> {
            let wanted: Vec<_> = repos.iter().map(|r| wanted(r)).collect();
            let cards = places::cards(&wanted, Some(&self.root()), key, &self.trees());
            let choice = |card: places::PlaceCard| {
                let (plan, tree) = match card.state {
                    PlaceState::New { plan } => (Some(plan), None),
                    PlaceState::There { mut trees } => (None, Some(trees.remove(0))),
                    PlaceState::Problem { message } => panic!("{message}"),
                };
                PlaceChoice {
                    repo: card.repo,
                    plan,
                    base: None,
                    dir: tree.as_ref().map(|t| t.dir.clone()),
                    branch: tree.map(|t| t.branch),
                }
            };
            cards.into_iter().map(choice).collect()
        }

        fn click(&self, key: &str, version: u32, choices: &[PlaceChoice]) -> Result<(), String> {
            let done = self.pipes.approve(
                key,
                version,
                choices,
                &[],
                Some(&self.root()),
                &self.trees(),
            );
            self.settle();
            done.map_err(|e| e.code)
        }

        fn add(&self, key: &str, choices: &[PlaceChoice]) -> Result<(), String> {
            let (root, trees) = (self.root(), self.trees());
            let done = self
                .pipes
                .add_repos(key, "code", choices, Some(&root), &trees);
            self.settle();
            done.map_err(|e| e.code)
        }

        /// At the approval of a solution that needs `api`.
        fn proposed(&self, key: &str) -> String {
            let chat = self.start(key);
            self.end(&chat, SOLUTION);
            self.sent();
            chat
        }
    }

    fn wanted(name: &str) -> WantedRepo {
        WantedRepo {
            name: name.into(),
            why: "why".into(),
        }
    }

    fn solution(text: &str, repos: &[&str]) -> String {
        let repos: Vec<_> = repos.iter().map(|r| wanted(r)).collect();
        let block = serde_json::json!({ "text": text, "repos": repos, "decisions": [] });
        format!("```jirmux-result\n{block}\n```")
    }

    /// Making a worktree of `repo` waits: until it does, and what lets it go on.
    fn slow_checkout(repo: &Path) -> (impl Fn(), impl Fn()) {
        let hooks = repo.with_extension("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let (began, go) = (hooks.join("began"), hooks.join("go"));
        let body = format!(
            "touch '{}'; i=0; while [ ! -e '{}' ] && [ $i -lt 1500 ]; do sleep 0.02; i=$((i+1)); done",
            began.display(),
            go.display()
        );
        script(&hooks.join("post-checkout"), &body);
        git(repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let wait = move || {
            let end = Instant::now() + Duration::from_secs(20);
            while !began.exists() {
                assert!(Instant::now() < end, "no checkout");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        (wait, move || std::fs::write(&go, "").unwrap())
    }

    #[test]
    fn two_approvals_make_one() {
        let f = Fixture::started();
        let api = f.repo("api");
        f.proposed("K-1");
        let choices = f.choices("K-1", &["api"]);
        let (wait, go) = slow_checkout(&api);
        std::thread::scope(|s| {
            let first = s.spawn(|| f.click("K-1", 1, &choices));
            wait();
            assert_eq!(f.click("K-1", 1, &choices), Err("busy".into()));
            assert_eq!(f.add("K-1", &[]), Err("busy".into()));
            // Neither the worker nor another task waits for git.
            f.start("K-2");
            f.is("K-2", "solution", Working, None);
            assert_eq!(f.click("K-2", 1, &[]), Err("plan_changed".into()));
            go();
            assert_eq!(first.join().unwrap(), Ok(()));
        });
        // One that comes later is refused too.
        assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
        let code = f.chat("K-1", "code");
        let sent = f.sent();
        let told: Vec<_> = sent.iter().filter(|(chat, _)| *chat == code).collect();
        assert_eq!(told.len(), 1);
        let tree = f.trees().join("K-1/api");
        assert!(told[0].1.contains(tree.to_str().unwrap()));
        let trees = worktree::task_repos(&f.trees().join("K-1"));
        assert_eq!(trees.len(), 1);
        let place = Place {
            repo: "api".into(),
            path: tree,
            start: git(&api, &["rev-parse", "HEAD"]),
        };
        assert_eq!(f.pipes.run("K-1").unwrap().places, [place]);
    }

    #[test]
    fn what_cannot_be_approved_makes_nothing() {
        let f = Fixture::started();
        f.repo("api");
        let chat = f.start("K-1");
        let choices = f.choices("K-1", &["api"]);
        // Nothing is proposed yet.
        assert_eq!(f.click("K-1", 0, &choices), Err("plan_changed".into()));
        assert_eq!(f.add("K-1", &choices), Err("plan_changed".into()));
        f.end(&chat, SOLUTION);
        f.world.begin_turn(&chat);
        f.end(&chat, &solution("Two", &["api"]));
        assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
        // A decision that is not there.
        let pick = [Pick {
            decision: 1,
            option: 1,
        }];
        let (root, trees) = (f.root(), f.trees());
        let picked = f
            .pipes
            .approve("K-1", 2, &choices, &pick, Some(&root), &trees);
        assert_eq!(picked.unwrap_err().code, "error");
        // A choice that does not fit; the claim is not kept.
        assert_eq!(f.click("K-1", 2, &[]), Err("error".into()));
        assert_eq!(f.click("nobody", 1, &choices), Err("error".into()));
        assert!(!f.trees().exists());
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(f.click("K-1", 2, &choices), Ok(()));
        f.is("K-1", "code", Working, None);
        f.pipes.shutdown();
        let quit = f.pipes.approve("K-1", 2, &choices, &[], None, &f.trees());
        assert_eq!(quit.unwrap_err().message, QUITTING);
    }

    #[test]
    fn a_solution_that_comes_while_git_works_is_not_approved() {
        let f = Fixture::started();
        let api = f.repo("api");
        let chat = f.proposed("K-1");
        let choices = f.choices("K-1", &["api"]);
        let (wait, go) = slow_checkout(&api);
        std::thread::scope(|s| {
            let first = s.spawn(|| f.click("K-1", 1, &choices));
            wait();
            f.world.begin_turn(&chat);
            f.end(&chat, &solution("Two", &["api"]));
            go();
            assert_eq!(first.join().unwrap(), Err("plan_changed".into()));
        });
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(f.pipes.run("K-1").unwrap().places, []);
        // What was made is used by the next one.
        let choices = f.choices("K-1", &["api"]);
        assert_eq!(choices[0].dir.as_deref(), Some("api"));
        assert_eq!(f.click("K-1", 2, &choices), Ok(()));
        f.is("K-1", "code", Working, None);
    }

    #[test]
    fn a_run_made_anew_is_not_approved_by_an_old_card() {
        let f = Fixture::started();
        f.repo("api");
        f.proposed("K-1");
        let choices = f.choices("K-1", &["api"]);
        f.pipes.start_over(&issue("K-1", None)).unwrap();
        f.settle();
        f.end(&f.chat("K-1", "solution"), &solution("Two", &["api"]));
        assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
        assert_eq!(f.click("K-1", 2, &choices), Ok(()));
    }

    #[test]
    fn what_was_approved_is_not_asked_again() {
        let f = Fixture::started();
        let api = f.repo("api");
        f.repo("web");
        f.repo("docs");
        let chat = f.proposed("K-1");
        assert_eq!(f.click("K-1", 1, &f.choices("K-1", &["api"])), Ok(()));
        let start = git(&api, &["rev-parse", "HEAD"]);
        // The Implementer has committed, and is in the middle of more.
        let tree = f.trees().join("K-1/api");
        git(&tree, &["commit", "-q", "--allow-empty", "-m", "work"]);
        std::fs::write(tree.join("new"), "x").unwrap();
        f.world.begin_turn(&chat);
        f.end(&chat, &solution("Two", &["api", "web"]));
        // The card was opened before `api` was approved.
        let both = f.choices("K-1", &["api", "web"]);
        assert_eq!(f.click("K-1", 2, &both), Err("plan_changed".into()));
        assert!(!f.trees().join("K-1/web").exists());
        assert_eq!(f.click("K-1", 2, &both[1..]), Ok(()));
        let run = f.pipes.run("K-1").unwrap();
        assert_eq!(run.approved.as_ref().unwrap().text, "Two");
        let names: Vec<_> = run.places.iter().map(|p| p.repo.as_str()).collect();
        assert_eq!(names, ["api", "web"]);
        assert_eq!(run.places[0].start, start);

        // One more, asked for together with one that is there.
        f.sent();
        let code = f.chat("K-1", "code");
        f.end(
            &code,
            "```jirmux-result\n{\"needs_repos\": [{\"name\": \"docs\"}, {\"name\": \"api\"}]}\n```",
        );
        assert_eq!(f.add("K-1", &[]), Err("error".into()));
        assert_eq!(f.add("K-1", &f.choices("K-1", &["docs"])), Ok(()));
        f.is("K-1", "code", Working, None);
        let sent = f.sent();
        assert_eq!(sent.len(), 1);
        for repo in ["docs", "api"] {
            let path = f.trees().join("K-1").join(repo);
            assert!(sent[0].1.contains(path.to_str().unwrap()), "{}", sent[0].1);
        }
        assert_eq!(f.pipes.run("K-1").unwrap().places[0].start, start);
        assert_eq!(f.add("K-1", &[]), Err("plan_changed".into()));
    }

    #[test]
    fn a_panic_gives_the_claim_back() {
        let f = Fixture::new();
        let caught = caught(|| {
            let _claim = f.pipes.claim("K-1", Doing::Making).unwrap();
            assert_eq!(
                f.pipes.claim("K-1", Doing::Making).err().unwrap().code,
                "busy"
            );
            assert!(f.pipes.claim("K-2", Doing::Making).is_ok());
            panic!("git");
        });
        assert!(caught.is_err());
        assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
    }

    #[test]
    fn a_new_analysis_is_told_to_the_architect() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.end(&chat, SOLUTION);
        f.sent();
        // Not newer.
        f.pipes.analysis_done("K-1");
        f.settle();
        assert_eq!(f.sent(), []);
        lock(&f.world.analyses).insert("K-1".into(), 6);
        f.pipes.analysis_done("K-1");
        f.settle();
        assert_eq!(f.sent(), [(chat, prompts::analysis_redone(false))]);
    }

    #[test]
    fn go_on_waits_for_the_end_of_the_stopped_turn() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.end(&chat, QUESTION);
        f.world.begin_turn(&chat);
        f.settle();
        f.sent();
        f.world.slow_stop.store(true, SeqCst);
        f.pipes.ask("K-1", Event::Stop).unwrap();
        f.pipes.ask("K-1", Event::Continue).unwrap();
        f.settle();
        assert_eq!(*lock(&f.world.stops), std::slice::from_ref(&chat));
        assert_eq!(f.sent(), []);
        f.world.end_turn(&chat, "", true);
        f.settle();
        assert_eq!(f.sent(), [(chat, prompts::go_on())]);
    }

    /// The turn ends while the engine tells its chat something new.
    #[test]
    fn a_turn_that_ends_as_it_is_told_a_new_solution_does_not_make_it_ready() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        let chat = f.code("K-1", &api);
        let architect = f.chat("K-1", "solution");
        f.world.begin_turn(&architect);
        f.end(&architect, &SOLUTION.replace("One", "Two"));
        f.sent();
        let (began, go) = hold(&f.world.hold);
        f.ask_approval("K-1", &api);
        began.recv().unwrap();
        f.world.end_turn(&chat, CODE, false);
        go.send(()).unwrap();
        f.settle();
        assert_eq!(f.sent().len(), 1);
        f.is("K-1", "code", Working, None);
        f.is("K-1", "ready", Waiting, None);
        f.end(&chat, CODE);
        f.is("K-1", "ready", Done, None);
    }

    fn approved(run: &Run) -> bool {
        run.approved.is_some()
    }

    fn held(run: &Run) -> Option<super::Hold> {
        run.factory.as_ref()?.hold.clone()
    }

    impl Fixture {
        /// The worktree of `api` can be made.
        fn may_make(&self, path: &Path) {
            let start = crate::git::line(path, &["rev-parse", "HEAD"]);
            self.may_make_from(path, &start.unwrap_or_else(|| "abc".into()));
        }

        fn may_make_from(&self, path: &Path, start: &str) {
            let place = Place {
                repo: "api".into(),
                path: path.into(),
                start: start.into(),
            };
            *lock(&self.world.made) = Some(Ok(vec![place]));
        }
    }

    #[test]
    fn a_task_handed_over_goes_to_ready_by_itself() {
        let f = Fixture::started();
        let api = f.tmp.path().join("api");
        repo(&api);
        f.may_make(&api);
        let chat = f.start_handed("K-1");
        f.end(&chat, SOLUTION);
        f.until("K-1", approved);
        f.end(&f.chat("K-1", "code"), CODE);
        assert!(f.pipes.run("K-1").unwrap().is_ready());
        assert_eq!(f.news(), [told("K-1", News::Ready, "ready")]);
        // The claim was given back.
        assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
    }

    #[test]
    fn slow_worktrees_hold_up_nobody() {
        let f = Fixture::started();
        f.may_make(f.tmp.path());
        let chat = f.start_handed("K-1");
        let (began, go) = hold(&f.world.hold_places);
        f.end(&chat, SOLUTION);
        began.recv().unwrap();
        f.start("K-2");
        f.is("K-2", "solution", Working, None);
        f.is("K-1", "approval", Waiting, None);
        assert_eq!(f.pipes.close("K-1").unwrap_err().code, "busy");
        go.send(()).unwrap();
        f.until("K-1", approved);
    }

    #[test]
    fn what_the_rule_refuses_is_the_users() {
        let mut f = Fixture::started();
        let there = super::Hold::Worktree {
            repo: Some("api".into()),
            message: "there".into(),
        };
        *lock(&f.world.made) = Some(Err(there.clone()));
        let chat = f.start_handed("K-1");
        f.end(&chat, SOLUTION);
        f.until("K-1", |run| held(run).is_some());
        assert_eq!(f.news(), [told("K-1", News::Approval, "approval")]);
        f.restart();
        assert_eq!(held(&f.pipes.run("K-1").unwrap()), Some(there));
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(f.news(), []);
    }

    #[test]
    fn a_panic_while_making_worktrees_is_told() {
        let f = Fixture::started();
        let chat = f.start_handed("K-1");
        f.end(&chat, SOLUTION);
        f.until("K-1", |run| held(run).is_some());
        let Some(super::Hold::Worktree { message, .. }) = held(&f.pipes.run("K-1").unwrap()) else {
            panic!("another hold");
        };
        assert!(message.contains("git broke"), "{message}");
        assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
    }

    #[test]
    fn worktrees_that_cannot_be_made_now_are_told() {
        let f = Fixture::started();
        let chat = f.start_handed("K-1");
        let claim = f.pipes.claim("K-1", Doing::Making).unwrap();
        f.end(&chat, SOLUTION);
        f.until("K-1", |run| held(run).is_some());
        drop(claim);
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    }

    #[test]
    fn a_quit_while_they_are_made_checks_again() {
        let mut f = Fixture::started();
        f.may_make(f.tmp.path());
        let chat = f.start_handed("K-1");
        let (began, go) = hold(&f.world.hold_places);
        f.end(&chat, SOLUTION);
        began.recv().unwrap();
        // Handed over with a check that nobody ends.
        let (again, go_again) = hold(&f.world.hold_places);
        f.restart();
        again.recv().unwrap();
        go.send(()).unwrap();
        f.is("K-1", "approval", Waiting, None);
        assert!(!approved(&f.pipes.run("K-1").unwrap()));
        go_again.send(()).unwrap();
        f.until("K-1", approved);
    }

    #[test]
    fn starting_over_keeps_the_hand_over() {
        let f = Fixture::started();
        f.start("K-1");
        f.pipes.start_over(&issue("K-1", None)).unwrap();
        assert_eq!(f.pipes.run("K-1").unwrap().factory, None);
        f.pipes.hand_over(&issue("K-1", None), false).unwrap();
        // Of the analysis there is now, and with nothing held.
        lock(&f.world.analyses).insert("K-1".into(), 6);
        f.pipes.start_over(&issue("K-1", None)).unwrap();
        let handed = f.saved("K-1").factory.unwrap();
        assert_eq!((handed.analysis_at, handed.hold), (6, None));
    }

    #[test]
    fn a_hand_over_starts_what_can_be_started() {
        let f = Fixture::started();
        let hand = |key| f.pipes.hand_over(&issue(key, None), false);
        assert_eq!(hand("K-1"), Err(NOT_ANALYSED.into()));
        assert_eq!(f.pipes.run("K-1"), None);
        // Nothing to approve in it.
        f.analysed("K-1");
        let mut scheme = Scheme::plain();
        let left = ["analysis", "solution", "ready"];
        scheme.steps.retain(|s| left.contains(&s.id.as_str()));
        scheme.steps[2].after = vec!["solution".into()];
        *lock(&f.world.scheme) = Some(scheme);
        // It writes no code, and calls the user as any other.
        hand("K-1").unwrap();
        f.settle();
        f.end(&f.chat("K-1", "solution"), QUESTION);
        assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
        *lock(&f.world.scheme) = None;
        f.analysed("K-2");
        hand("K-2").unwrap();
        hand("K-2").unwrap();
        assert!(f.saved("K-2").factory.is_some());
    }

    #[test]
    fn a_task_not_handed_over_tells_nothing() {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.end(&chat, QUESTION);
        f.is("K-1", "solution", NeedsYou, Some(Why::Question));
        f.world.begin_turn(&chat);
        f.end(&chat, SOLUTION);
        f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
        lock(&f.world.fails).insert("K-2".into(), "error");
        f.start("K-2");
        f.is("K-2", "solution", NeedsYou, failed("it error"));
        assert_eq!(f.news(), []);
    }

    #[test]
    fn priorities() {
        let rank = |p| priority_rank(Some(p));
        let ranks = [
            ("Blocker", 0),
            ("highest", 1),
            ("CRITICAL", 1),
            ("High", 2),
            ("Major", 2),
            ("Medium", 3),
            ("Normal", 3),
            ("Whatever", 3),
            ("Low", 4),
            ("Minor", 4),
            ("Lowest", 5),
            ("Trivial", 5),
        ];
        for (name, expected) in ranks {
            assert_eq!(rank(name), expected, "{name}");
        }
        assert_eq!(priority_rank(None), 3);
    }

    // ---- the review ----

    impl Fixture {
        /// With a review after the code, and nothing else.
        fn reviewing() -> Fixture {
            let f = Fixture::started();
            *lock(&f.world.scheme) = Some(Scheme::without_tests());
            f
        }

        /// The code is done, with one more commit in the worktree that is returned.
        fn coded(&self, key: &str) -> PathBuf {
            let api = self.tmp.path().join(key);
            repo(&api);
            let start = head(&api);
            let chat = self.start(key);
            self.end(&chat, SOLUTION);
            self.ask_approval_from(key, &api, &start);
            self.settle();
            commit(&api);
            self.end(&self.chat(key, "code"), CODE);
            api
        }

        /// The user has the Implementer do something more.
        fn more_code(&self, key: &str) {
            let code = self.chat(key, "code");
            self.world.begin_turn(&code);
            self.end(&code, CODE);
        }

        fn wait(&self, what: &str, wanted: impl Fn() -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !wanted() {
                assert!(Instant::now() < end, "{what}");
                std::thread::sleep(Duration::from_millis(2));
            }
            self.settle();
        }

        fn jobs(&self) -> Vec<(String, Job)> {
            lock(&self.world.reviews).clone()
        }

        fn begun(&self, n: usize) {
            self.wait("no review", || self.jobs().len() == n);
        }
    }

    fn head(repo: &Path) -> String {
        git(repo, &["rev-parse", "HEAD"]).trim().into()
    }

    fn commit(repo: &Path) {
        git(repo, &["commit", "-q", "--allow-empty", "-m", "more"]);
    }

    #[test]
    fn the_commits_are_reviewed_and_then_those_of_the_fix() {
        let f = Fixture::reviewing();
        let found = finding(Severity::Major, "It is lost");
        lock(&f.world.reviewed).push_back(Ok(vec![found]));
        let api = f.coded("K-1");
        let start = git(&api, &["rev-parse", "HEAD~1"]).trim().to_string();
        // What is found goes back by itself.
        f.until("K-1", |run| run.fixing.rounds == 1);
        let first = head(&api);
        let (_, job) = f.jobs().remove(0);
        assert_eq!((&job.from, &job.to, job.whole), (&start, &first, true));
        assert_eq!((job.repo.as_str(), &job.tree), ("api", &api));
        assert!(job.scope.contains(&format!("git diff {start} {first}")));
        assert!(job.goal.contains("One"), "{}", job.goal);

        commit(&api);
        let answer = r#"{"repos": [{"repo": "api", "done": "All"}], "answers": [{"finding": 1, "answer": "fixed"}]}"#;
        f.end(
            &f.chat("K-1", "code"),
            &format!("```jirmux-result\n{answer}\n```"),
        );
        f.until("K-1", Run::is_ready);
        let (_, job) = f.jobs().remove(1);
        assert_eq!(
            (&job.from, &job.to, job.whole),
            (&first, &head(&api), false)
        );
        assert!(job.scope.contains("R1") && job.scope.contains("It is lost"));
        assert_eq!(f.jobs().len(), 2);
    }

    #[test]
    fn a_rewritten_history_is_reviewed_whole() {
        let f = Fixture::reviewing();
        let api = f.coded("K-1");
        let start = git(&api, &["rev-parse", "HEAD~1"]).trim().to_string();
        f.until("K-1", Run::is_ready);
        git(
            &api,
            &["commit", "-q", "--allow-empty", "--amend", "-m", "other"],
        );
        f.more_code("K-1");
        f.until("K-1", Run::is_ready);
        let (_, job) = f.jobs().remove(1);
        assert_eq!((&job.from, &job.to, job.whole), (&start, &head(&api), true));
    }

    #[test]
    fn without_commits_there_is_nothing_to_review() {
        let f = Fixture::reviewing();
        let api = f.tmp.path().join("api");
        repo(&api);
        let chat = f.start("K-1");
        f.end(&chat, SOLUTION);
        f.ask_approval_from("K-1", &api, &head(&api));
        f.settle();
        f.end(&f.chat("K-1", "code"), CODE);
        f.until("K-1", Run::is_ready);
        assert!(f.jobs().is_empty());
    }

    #[test]
    fn one_review_at_once() {
        let f = Fixture::reviewing();
        lock(&f.world.config).tasks = 9;
        f.world.long_review.store(true, SeqCst);
        f.coded("K-1");
        f.begun(1);
        f.coded("K-2");
        f.is("K-1", "review", Working, None);
        f.is("K-2", "review", Waiting, None);
        assert_eq!(f.jobs().len(), 1);
        f.world.long_review.store(false, SeqCst);
        f.until("K-2", Run::is_ready);
        // As many as the user says.
        f.world.long_review.store(true, SeqCst);
        lock(&f.world.config).reviews = 2;
        for key in ["K-3", "K-4", "K-5"] {
            f.coded(key);
        }
        f.begun(4);
        f.is("K-4", "review", Working, None);
        f.is("K-5", "review", Waiting, None);
        f.world.long_review.store(false, SeqCst);
        f.until("K-5", Run::is_ready);
    }

    #[test]
    fn another_review_waits_for_the_end_of_the_stopped_one() {
        let f = Fixture::reviewing();
        lock(&f.world.config).reviews = 9;
        f.world.long_review.store(true, SeqCst);
        let api = f.coded("K-1");
        f.begun(1);
        commit(&api);
        f.more_code("K-1");
        f.begun(2);
        assert_eq!(f.world.stopped_reviews.load(SeqCst), 1);
        f.world.long_review.store(false, SeqCst);
        f.until("K-1", Run::is_ready);
        assert_eq!(f.pipes.run("K-1").unwrap().commits["api"], head(&api));
    }

    #[test]
    fn commits_that_come_meanwhile_make_it_void() {
        let f = Fixture::reviewing();
        f.world.long_review.store(true, SeqCst);
        let api = f.coded("K-1");
        f.begun(1);
        commit(&api);
        f.world.long_review.store(false, SeqCst);
        f.until("K-1", Run::is_ready);
        assert_eq!(f.jobs().len(), 2);
        assert_eq!(f.jobs()[1].1.to, head(&api));
    }

    #[test]
    fn a_quit_stops_the_review() {
        let mut f = Fixture::reviewing();
        f.world.long_review.store(true, SeqCst);
        f.coded("K-1");
        f.begun(1);
        f.pipes.shutdown();
        // It has waited for its end.
        assert_eq!(f.world.stopped_reviews.load(SeqCst), 1);
        assert_eq!(f.saved("K-1").steps["review"].state, Working);
        // And begins it anew by itself.
        f.world.long_review.store(false, SeqCst);
        f.restart();
        f.until("K-1", Run::is_ready);
    }

    #[test]
    fn closing_stops_the_review() {
        let f = Fixture::reviewing();
        f.world.long_review.store(true, SeqCst);
        f.coded("K-1");
        f.begun(1);
        f.pipes.close("K-1").unwrap();
        f.wait("it goes on", || f.world.stopped_reviews.load(SeqCst) == 1);
        assert_eq!(f.pipes.run("K-1"), None);
    }

    #[test]
    fn a_failed_review_is_tried_once_more() {
        let f = Fixture::reviewing();
        let broken = || Err(Failure::Other("it broke".into()));
        lock(&f.world.reviewed).extend([broken(), broken()]);
        f.coded("K-1");
        f.until("K-1", |run| run.steps["review"].state == NeedsYou);
        f.is("K-1", "review", NeedsYou, failed("it broke"));
        assert_eq!(f.jobs().len(), 2);
        let step = "review".to_string();
        f.pipes.ask("K-1", Event::Retry { step }).unwrap();
        f.until("K-1", Run::is_ready);
    }

    #[test]
    fn a_limit_of_a_review_holds_everyone() {
        let f = Fixture::reviewing();
        let of = Some("seven_day".to_string());
        let limit = Failure::Limit {
            until: Some(2000),
            of,
        };
        lock(&f.world.reviewed).push_back(Err(limit));
        f.coded("K-1");
        f.until("K-1", |run| run.steps["review"].state == Interrupted);
        f.start_waiting("K-2");
        f.world.clock.store(2001, SeqCst);
        f.tick();
        f.until("K-1", Run::is_ready);
        f.is("K-2", "solution", Working, None);
    }

    #[test]
    fn a_moved_branch_is_told() {
        let f = Fixture::reviewing();
        f.world.long_review.store(true, SeqCst);
        let api = f.coded("K-1");
        f.begun(1);
        let moved = || moved(&f.pipes.run("K-1").unwrap());
        commit(&api);
        // It is being checked.
        assert_eq!(moved(), [""; 0]);
        f.world.long_review.store(false, SeqCst);
        f.until("K-1", Run::is_ready);
        assert_eq!(moved(), [""; 0]);
        commit(&api);
        assert_eq!(moved(), ["api"]);
        f.pipes.check_again("K-1").unwrap();
        f.wait("not checked", || moved().is_empty());
        f.until("K-1", Run::is_ready);
        assert_eq!(f.jobs().last().unwrap().1.to, head(&api));
    }

    #[test]
    fn a_worktree_that_is_gone_hides_no_other() {
        let f = Fixture::reviewing();
        let api = f.coded("K-1");
        f.until("K-1", Run::is_ready);
        let mut run = f.pipes.run("K-1").unwrap();
        run.places.insert(
            0,
            Place {
                repo: "web".into(),
                path: f.tmp.path().join("gone"),
                start: "abc".into(),
            },
        );
        commit(&api);
        assert_eq!(moved(&run), ["api"]);
        std::fs::remove_dir_all(&api).unwrap();
        let said = f.pipes.check_again("K-1").unwrap_err();
        assert!(said.contains("api"), "{said}");
    }

    #[test]
    fn commits_made_beside_are_looked_at_for_stored_data() {
        let f = Fixture::reviewing();
        let api = f.tmp.path().join("api");
        repo(&api);
        let chat = f.start("K-1");
        f.end(&chat, SOLUTION);
        f.pipes.ask("K-1", Event::HandOver).unwrap();
        f.ask_approval_from("K-1", &api, &head(&api));
        f.settle();
        commit(&api);
        f.end(&f.chat("K-1", "code"), CODE);
        f.until("K-1", Run::is_ready);
        std::fs::create_dir_all(api.join("migrations")).unwrap();
        std::fs::write(api.join("migrations/1.sql"), "x").unwrap();
        git(&api, &["add", "."]);
        commit(&api);
        f.pipes.check_again("K-1").unwrap();
        f.until("K-1", |run| {
            matches!(run.steps["code"].why, Some(Why::StoredData { .. }))
        });
    }

    #[test]
    fn commits_nobody_has_looked_at_are_looked_at_once() {
        let f = Fixture::reviewing();
        let api = f.coded("K-1");
        f.until("K-1", Run::is_ready);
        let mut run = f.pipes.run("K-1").unwrap();
        run.factory = Some(factory::HandOver {
            at: 1,
            analysis_at: 1,
            hold: None,
            fixes: true,
        });
        std::fs::write(api.join("1.sql"), "x").unwrap();
        git(&api, &["add", "."]);
        commit(&api);
        // As the end of Unit QA's turn has taken them.
        run.commits = commits(&run.places).unwrap();
        let touched = |run: &Run| match come_beside(run).unwrap() {
            Event::Commits(_, touched) => touched.unwrap().len(),
            _ => panic!(),
        };
        assert_eq!(touched(&run), 1);
        let event = come_beside(&run).unwrap();
        run.apply(event, 1).unwrap();
        assert!(matches!(
            run.steps["code"].why,
            Some(Why::StoredData { .. })
        ));
        assert_eq!(touched(&run), 0);
    }

    #[test]
    fn without_a_check_nothing_has_moved() {
        let f = Fixture::reviewing();
        *lock(&f.world.scheme) = Some(Scheme::plain());
        let api = f.coded("K-1");
        f.until("K-1", Run::is_ready);
        commit(&api);
        assert_eq!(moved(&f.pipes.run("K-1").unwrap()), [""; 0]);
    }
}
