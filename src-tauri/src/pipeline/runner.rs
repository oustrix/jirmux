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
use super::command_step::{Broken, CommandOutcome, CommandRun, Commanded, Task};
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
/// So many parts of one task are at work when another begins; those that go on may
/// exceed it, as with the other limits.
const PARTS_AT_ONCE: usize = 3;
/// How long `shutdown` waits for what is being done.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
/// How often a call that waits for the worker looks whether jirmux quits.
const ANSWER_POLL: Duration = Duration::from_millis(100);

const NOT_STARTED: &str = "The factory is not loaded yet";
const QUITTING: &str = "jirmux is quitting";
pub(super) const NOT_ANALYSED: &str = "The task has to be analysed first";
const WORKER_FAILED: &str = "The factory could not do this: see its state and try again";

/// The rest of the app, as the pipelines see it. Called on the worker's thread
/// with nothing locked, but for `make_places`, `review` and `command`. The calls may be slow and may lead to `chat_event` or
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
    /// Runs the command of a step in one repository, under the same terms.
    fn command(&self, key: &str, task: &Task, cancel: &Cancel) -> Result<CommandRun, Broken>;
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
    /// The reviews and commands that go on, by task and step. One that was stopped is
    /// here until its last process is gone.
    own: Mutex<BTreeMap<(String, String), Own>>,
    own_over: Condvar,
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

/// What jirmux runs itself in a step.
struct Own {
    cancel: Cancel,
    review: bool,
}

/// It goes on until this is dropped.
struct GoingOn {
    pipes: Arc<Pipelines>,
    at: (String, String),
}

impl Drop for GoingOn {
    fn drop(&mut self) {
        lock(&self.pipes.own).remove(&self.at);
        self.pipes.own_over.notify_all();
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
            own: Mutex::default(),
            own_over: Condvar::new(),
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
    /// the chats a quit stops would pass for stopped by the user. The reviews and
    /// commands are stopped. Returns when what is being done is over, or after a short wait.
    pub fn shutdown(&self) {
        let mut gate = lock(&self.gate);
        gate.stopped = true;
        self.tell(Message::Quit);
        let waited = self
            .idle
            .wait_timeout_while(gate, SHUTDOWN_WAIT, |gate| gate.busy);
        drop(waited);
        // From here on none begins.
        let own = lock(&self.own);
        for one in own.values() {
            one.cancel.cancel(CancelReason::Shutdown);
        }
        // They get their time also after a slow end of the rest.
        let _ = self
            .own_over
            .wait_timeout_while(own, SHUTDOWN_WAIT, |own| !own.is_empty());
    }

    /// The review or the command of `step`, or all of the task.
    fn stop_own(&self, key: &str, step: Option<&str>) {
        for ((of, at), own) in lock(&self.own).iter() {
            if of == key && step.is_none_or(|step| step == at) {
                own.cancel.cancel(CancelReason::User);
            }
        }
    }

    fn go_on(self: &Arc<Self>, key: &str, step: &str, review: bool) -> (Cancel, GoingOn) {
        let (cancel, at) = (Cancel::default(), (key.to_string(), step.to_string()));
        let own = Own {
            cancel: cancel.clone(),
            review,
        };
        lock(&self.own).insert(at.clone(), own);
        let pipes = self.clone();
        (cancel, GoingOn { pipes, at })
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
                    let places = run.places_to_check(&step);
                    let repos = match run.leaves_no_files(&step) {
                        true => Vec::new(),
                        false => uncommitted(&places)?,
                    };
                    let commits = commits(&places)?;
                    let touched = match run.looks_for_data(&step) && repos.is_empty() {
                        true => touched(&places)?,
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
            Action::Command { step, check } => {
                self.command(&run, step, check);
                None
            }
            Action::StopOwn { step } => {
                self.pipes.stop_own(key, Some(&step));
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

    /// Does what jirmux runs itself in a step, on a thread of its own, which always
    /// answers. It is begun once at a time: see `next`.
    fn run_own(
        &self,
        run: &Run,
        step: &str,
        work: impl FnOnce(&Run, &Cancel) -> Event + Send + 'static,
    ) {
        let (pipes, run) = (self.pipes.clone(), run.clone());
        let (cancel, going_on) = pipes.go_on(&run.issue.key, step, run.is_review(step));
        std::thread::spawn(move || {
            let event = work(&run, &cancel);
            // The answer lets the worker begin another at once.
            drop(going_on);
            pipes.post(&run.issue.key, event);
        });
    }

    /// Has all commits of the run reviewed.
    fn review(&self, run: &Run, step: String, check: u32) {
        let (pipes, world) = (self.pipes.clone(), self.world.clone());
        self.run_own(run, &step.clone(), move |run, cancel| {
            let key = &run.issue.key;
            let look = || {
                review_all(run, |job| {
                    if cancel.is_cancelled() {
                        return Err(Failure::Stopped);
                    }
                    let on_stage = |stage: &str| {
                        let event = Event::OwnStage {
                            step: step.clone(),
                            check,
                            repo: job.repo.clone(),
                            stage: Some(stage.into()),
                        };
                        pipes.post(key, event);
                    };
                    world.review(key, job, cancel, &on_stage)
                })
            };
            let outcome = caught(look).unwrap_or_else(|e| Err(Failure::Other(e)));
            Event::ReviewEnded {
                step,
                check,
                outcome,
            }
        });
    }

    /// Runs the command of a step where there are new commits.
    fn command(&self, run: &Run, step: String, check: u32) {
        let (pipes, world) = (self.pipes.clone(), self.world.clone());
        self.run_own(run, &step.clone(), move |run, cancel| {
            let key = &run.issue.key;
            let look = || {
                command_all(run, &step, |task| {
                    if cancel.is_cancelled() {
                        return Err(Broken::Stopped);
                    }
                    let event = Event::OwnStage {
                        step: step.clone(),
                        check,
                        repo: task.repo.clone(),
                        stage: None,
                    };
                    pipes.post(key, event);
                    world.command(key, task, cancel)
                })
            };
            let outcome = caught(look).unwrap_or_else(|e| Err(Broken::Other(e)));
            Event::CommandEnded {
                step,
                check,
                outcome,
            }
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
        if run.is_command(&step.id) {
            // It runs the code: what came beside the pipeline is looked at before it.
            if let Ok(event) = come_beside(&run) {
                self.handle(key, event, None);
            }
            let step = step.id;
            let began = Event::CommandBegan { step: step.clone() };
            // Where the user is asked first, the turn is another's.
            let waits = || {
                let run = self.pipes.run(key);
                run.is_some_and(|run| !run.startable().contains(&step))
            };
            return self.handle(key, began, None) || waits();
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
        let own: Vec<_> = lock(&self.pipes.own)
            .iter()
            .map(|(at, own)| (at.clone(), own.review))
            .collect();
        let may_begin = |run: &Run, id: &str| {
            let key = &run.issue.key;
            if run.is_review(id) {
                let reviews = || own.iter().filter(|(_, review)| *review);
                let free = reviews().count() < config.reviews.max(1) as usize;
                return free && !reviews().any(|((of, _), _)| of == key);
            }
            if run.is_part(id) && run.parts_at_work() >= PARTS_AT_ONCE {
                return false;
            }
            // One that was stopped may not have ended yet.
            !own.iter().any(|((of, at), _)| of == key && at == id)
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
            .filter(|(run, id)| has_place(run, id) && may_begin(run, id))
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
        self.pipes.stop_own(key, None);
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

/// One repository after another, as `review_all`. What it leaves uncommitted would
/// stop the steps after it, so that is told here.
fn command_all(
    run: &Run,
    step: &str,
    go: impl Fn(&Task) -> Result<CommandRun, Broken>,
) -> Result<Commanded, Broken> {
    let kind = run.scheme.step(step).map(|s| &s.kind);
    let Some(PipeKind::Command { command, when_file }) = kind else {
        return Err(Broken::Other(format!("The step `{step}` has no command")));
    };
    let look = || commits(&run.places).map_err(Broken::Other);
    let commits = look()?;
    if commits != run.commits {
        // Nobody has looked at them for stored data yet.
        return Err(Broken::Other("New commits came before it began".into()));
    }
    let mut runs = Vec::new();
    for Place { repo, path, start } in &run.places {
        let has_file = when_file.as_ref().is_none_or(|f| path.join(f).is_file());
        runs.push(if commits[repo] == *start {
            CommandRun::none(repo, CommandOutcome::Unchanged)
        } else if !has_file {
            CommandRun::none(repo, CommandOutcome::NoFile)
        } else {
            // The one before may have taken long, and this one runs the code too.
            if look()? != commits {
                return Err(Broken::Other("New commits came while it worked".into()));
            }
            go(&Task {
                step: step.into(),
                repo: repo.clone(),
                tree: path.clone(),
                start: start.clone(),
                command: command.clone(),
            })?
        });
    }
    let dirty = uncommitted(&run.places).map_err(Broken::Other)?;
    if !dirty.is_empty() {
        return Err(Broken::Other(format!(
            "There are uncommitted changes in: {}. The command, or a step beside it, may have made them",
            dirty.join(", ")
        )));
    }
    if look()? != commits {
        return Err(Broken::Other("New commits came while it worked".into()));
    }
    Ok(Commanded { runs, commits })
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
mod tests;
