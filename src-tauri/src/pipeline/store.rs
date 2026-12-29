//! The runs on disk: `<KEY>/run.json` in `~/.jirmux/pipeline`.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::engine::Run;
use crate::analysis::store::{private_dir, write_atomic};
use crate::commands::safe_component;
use crate::jira::TaskKind;

const CLOSED: &str = "run.closed";

const LOCK_POLL: Duration = Duration::from_millis(100);
const ELSEWHERE: &str = "Another jirmux is running, and the factory works there. \
     To have it here, quit both and start this one again";

/// The right to run the pipelines of one `~/.jirmux`, as long as the file is
/// open: runs and agents' chats are written from memory, and two jirmux would
/// undo each other's work. The system gives it back with the process, however
/// that ends. Waits up to `wait` for one that is just quitting, as after an
/// update; the error is for the user.
pub fn lock_alone(path: &Path, wait: Duration) -> Result<File, String> {
    let cannot = |e: io::Error| {
        format!(
            "The factory does not work, as {} cannot be locked: {e}",
            path.display()
        )
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(cannot)?;
    }
    let mut options = OpenOptions::new();
    let file = options.create(true).append(true).mode(0o600).open(path);
    let file = file.map_err(cannot)?;
    let end = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < end => {
                std::thread::sleep(LOCK_POLL);
            }
            Err(TryLockError::WouldBlock) => return Err(ELSEWHERE.into()),
            Err(TryLockError::Error(e)) => return Err(cannot(e)),
        }
    }
}

pub struct RunStore {
    root: PathBuf,
}

impl RunStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The task's own folder: its key may not lead anywhere else.
    pub fn dir(&self, key: &str) -> io::Result<PathBuf> {
        safe_component(key).map_err(io::Error::other)?;
        Ok(self.root.join(key))
    }

    /// Every task that has a run, by key; an error for one that cannot be used.
    pub fn load_all(&self) -> Vec<(String, Result<Run, String>)> {
        let dirs = std::fs::read_dir(&self.root).inspect_err(|e| {
            if e.kind() != ErrorKind::NotFound {
                // `start` sets aside what was not seen here.
                eprintln!("Cannot read {}: {e}", self.root.display());
            }
        });
        let mut found: Vec<_> = dirs
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let key = e.file_name().to_string_lossy().into_owned();
                let path = e.path().join("run.json");
                // One that is there but cannot be read is told, not skipped.
                if !there(&path) {
                    return None;
                }
                let run = read(&path, &key).map_err(|e| format!("{}: {e}", path.display()));
                Some((key, run))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// Whether the task has a file, usable or not.
    pub fn has(&self, key: &str) -> bool {
        self.dir(key).is_ok_and(|dir| there(&dir.join("run.json")))
    }

    pub fn save(&self, run: &Run) -> io::Result<()> {
        let dir = self.dir(&run.issue.key)?;
        // Both quote the task and the code.
        for dir in [&self.root, &dir] {
            private_dir(dir)?;
        }
        let bytes = serde_json::to_vec(run).map_err(io::Error::other)?;
        write_atomic(&dir.join("run.json"), &bytes)
    }

    /// Puts a file that cannot be used out of the way of a new run, as
    /// `run.bad`.
    pub fn set_aside(&self, key: &str) -> io::Result<()> {
        match self.put_away(key, "run.bad") {
            // There was none, or the user has removed it.
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }

    /// Keeps the run of a closed pipeline as `run.closed`.
    pub fn close(&self, key: &str) -> io::Result<()> {
        self.put_away(key, CLOSED)
    }

    /// The user has closed a pipeline of the task.
    pub fn closed(&self, key: &str) -> bool {
        self.dir(key).is_ok_and(|dir| there(&dir.join(CLOSED)))
    }

    /// Those put away before stay: the next one is `<name>.2`, and so on.
    fn put_away(&self, key: &str, name: &str) -> io::Result<()> {
        let dir = self.dir(key)?;
        let mut to = dir.join(name);
        let mut n = 1;
        loop {
            match to.symlink_metadata() {
                Ok(_) => n += 1,
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
            to = dir.join(format!("{name}.{n}"));
        }
        std::fs::rename(dir.join("run.json"), to)
    }
}

/// One that cannot be looked at counts as there.
fn there(path: &Path) -> bool {
    !matches!(
        path.symlink_metadata(),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
    )
}

fn read(path: &Path, key: &str) -> Result<Run, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut run: Run = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if run.issue.key != key {
        return Err(format!("it is the run of {}", run.issue.key));
    }
    // An edit by hand must not let an agent change files before the approval.
    run.scheme.check(&run.agents).map_err(|e| e.message)?;
    let mut steps = run.scheme.steps.iter();
    if let Some(step) = steps.find(|s| !run.steps.contains_key(&s.id)) {
        return Err(format!("it has nothing about the step `{}`", step.id));
    }
    // One saved before the kind was known has none.
    run.issue.kind = TaskKind::of(&run.issue.issue_type, &run.issue.summary);
    // From before there was an Inbox: one that was looked at is not to fill it.
    run.filed.get_or_insert(run.seen);
    Ok(run)
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::jira::Issue;
    use crate::pipeline::agents::{Access, AgentStore};
    use crate::pipeline::scheme::{PipeKind, Scheme};

    fn run(key: &str) -> Run {
        let agents = AgentStore::new("/nowhere".into()).list().unwrap();
        let agents = agents.into_iter().map(|e| e.agent).collect();
        let issue = Issue {
            key: key.into(),
            ..Issue::default()
        };
        Run::new(issue, Scheme::plain(), agents, 5, 10)
    }

    #[test]
    fn one_jirmux_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new/pipeline.lock");
        let first = lock_alone(&path, Duration::ZERO).unwrap();
        let e = lock_alone(&path, Duration::ZERO).unwrap_err();
        assert!(e.contains("Another jirmux is running"), "{e}");
        // The first one is quitting.
        std::thread::scope(|s| {
            let second = s.spawn(|| lock_alone(&path, Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(50));
            drop(first);
            second.join().unwrap().unwrap();
        });
        // Not told as another jirmux.
        let e = lock_alone(tmp.path(), Duration::ZERO).unwrap_err();
        assert!(
            !e.contains("Another") && e.contains("cannot be locked"),
            "{e}"
        );
    }

    #[test]
    fn a_run_is_kept_privately() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pipeline");
        let store = RunStore::new(root.clone());
        assert!(store.load_all().is_empty());
        for key in ["K-2", "K-1"] {
            store.save(&run(key)).unwrap();
        }
        let expected = ["K-1", "K-2"].map(|key| (key.to_string(), Ok(run(key))));
        assert_eq!(store.load_all(), expected);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("K-1")), 0o700);
        assert_eq!(mode(&root.join("K-1/run.json")), 0o600);
    }

    #[test]
    fn a_run_from_before_the_kind_was_known_gets_it() {
        let tmp = tempfile::tempdir().unwrap();
        let store = RunStore::new(tmp.path().to_path_buf());
        let mut old = run("K-1");
        old.issue.summary = "[Аналитика] x".into();
        let mut json = serde_json::to_value(&old).unwrap();
        json["issue"].as_object_mut().unwrap().remove("kind");
        private_dir(&tmp.path().join("K-1")).unwrap();
        std::fs::write(tmp.path().join("K-1/run.json"), json.to_string()).unwrap();
        let [(_, Ok(loaded))] = &store.load_all()[..] else {
            panic!("not loaded");
        };
        assert_eq!(loaded.issue.kind, TaskKind::Analytics);
    }

    #[test]
    fn what_cannot_be_used_is_told_and_set_aside() {
        let tmp = tempfile::tempdir().unwrap();
        let store = RunStore::new(tmp.path().to_path_buf());
        let mut before_approval = run("K-3");
        for step in &mut before_approval.scheme.steps {
            if let PipeKind::Agent { access, .. } = &mut step.kind {
                *access = Some(Access::Edit);
            }
        }
        store.save(&before_approval).unwrap();
        for key in ["K-1", "K-2", "K-4", "K-5"] {
            std::fs::create_dir(tmp.path().join(key)).unwrap();
        }
        let file = |key: &str| tmp.path().join(key).join("run.json");
        std::fs::write(file("K-1"), "{").unwrap();
        std::fs::write(file("K-2"), serde_json::to_vec(&run("K-9")).unwrap()).unwrap();
        std::fs::create_dir(file("K-4")).unwrap();
        // K-5 has no run, only an empty folder.
        std::fs::write(tmp.path().join(".DS_Store"), "x").unwrap();
        let mut no_steps = run("K-6");
        no_steps.steps.clear();
        store.save(&no_steps).unwrap();
        store.save(&run("K-7")).unwrap();
        let closed = tmp.path().join("K-7");
        std::fs::set_permissions(&closed, Permissions::from_mode(0o000)).unwrap();
        let found = store.load_all();
        std::fs::set_permissions(&closed, Permissions::from_mode(0o700)).unwrap();
        let keys: Vec<_> = found.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["K-1", "K-2", "K-3", "K-4", "K-6", "K-7"]);
        for (key, run) in &found {
            let error = run.as_ref().unwrap_err();
            assert!(error.contains(&format!("{key}/run.json: ")), "{error}");
        }
        store.set_aside("K-1").unwrap();
        store.set_aside("K-1").unwrap();
        assert!(!file("K-1").exists());
        let bad = std::fs::read_to_string(tmp.path().join("K-1/run.bad")).unwrap();
        assert_eq!(bad, "{");
    }

    #[test]
    fn what_is_put_away_is_never_lost() {
        let tmp = tempfile::tempdir().unwrap();
        let store = RunStore::new(tmp.path().to_path_buf());
        let dir = tmp.path().join("K-1");
        assert!(!store.closed("K-1") && store.close("K-1").is_err());
        for i in 0..3 {
            store.save(&run("K-1")).unwrap();
            std::fs::write(dir.join("run.json"), format!("closed {i}")).unwrap();
            store.close("K-1").unwrap();
            assert!(store.closed("K-1") && !store.has("K-1"));
            std::fs::write(dir.join("run.json"), format!("bad {i}")).unwrap();
            store.set_aside("K-1").unwrap();
        }
        assert!(store.load_all().is_empty());
        let mut all: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        all.sort();
        let expected = [
            "bad 0", "bad 1", "bad 2", "closed 0", "closed 1", "closed 2",
        ];
        assert_eq!(all, expected);
    }

    #[test]
    fn a_key_leads_nowhere_else() {
        let tmp = tempfile::tempdir().unwrap();
        let store = RunStore::new(tmp.path().join("pipeline"));
        for key in ["", "..", "../K-1", "a/b"] {
            assert!(store.save(&run(key)).is_err(), "{key}");
            assert!(store.set_aside(key).is_err(), "{key}");
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }
}
