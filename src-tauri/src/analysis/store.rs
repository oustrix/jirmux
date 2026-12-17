//! On-disk storage for task analysis: `<KEY>.json` (state), `<KEY>.md` (result), `<KEY>.log`.

use serde::{Deserialize, Serialize};
use std::fs::{DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use ts_rs::TS;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Status {
    #[default]
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Stage {
    Context,
    Select,
    Deep,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default, TS)]
#[serde(default)]
#[ts(export)]
pub struct RepoMeta {
    pub name: String,
    pub branch: String,
    pub head: String,
    pub default_branch: Option<String>,
    pub indexed: bool,
    pub index_project: Option<String>,
    pub indexed_branch: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default, TS)]
#[serde(default)]
#[ts(export)]
pub struct AnalysisState {
    pub key: String,
    pub status: Status,
    /// With `Cancelled`: the user pressed Cancel. Otherwise the run was
    /// cancelled because its task left the board, and may be retried.
    pub cancelled_by_user: bool,
    pub stage: Option<Stage>,
    pub task_hash: Option<String>,
    pub task_updated: Option<String>,
    pub seen_updated: Option<String>,
    pub outdated: bool,
    pub pending_hash: Option<String>,
    /// Unix seconds.
    #[ts(type = "number | null")]
    pub pending_since: Option<i64>,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
    pub turns: u32,
    #[ts(type = "number")]
    pub tokens_in: u64,
    #[ts(type = "number")]
    pub tokens_out: u64,
    pub error: Option<String>,
    pub repos: Vec<RepoMeta>,
    pub without_index: Vec<String>,
    pub select_notes: Option<String>,
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, key: &str, ext: &str) -> PathBuf {
        self.root.join(format!("{key}.{ext}"))
    }

    pub fn load(&self, key: &str) -> Option<AnalysisState> {
        let s = std::fs::read_to_string(self.path(key, "json")).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn load_all(&self) -> Vec<AnalysisState> {
        let Ok(rd) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        rd.flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect()
    }

    pub fn save(&self, st: &AnalysisState) -> io::Result<()> {
        let s = serde_json::to_string_pretty(st).map_err(io::Error::other)?;
        self.write_atomic(&self.path(&st.key, "json"), s.as_bytes())
    }

    pub fn write_result(&self, key: &str, md: &str) -> io::Result<()> {
        self.write_atomic(&self.path(key, "md"), md.as_bytes())
    }

    pub fn read_result(&self, key: &str) -> Option<String> {
        std::fs::read_to_string(self.path(key, "md")).ok()
    }

    pub fn result_path(&self, key: &str) -> PathBuf {
        self.path(key, "md")
    }

    pub fn has_result(&self, key: &str) -> bool {
        self.path(key, "md").is_file()
    }

    pub fn log_path(&self, key: &str) -> PathBuf {
        self.path(key, "log")
    }

    /// Empties `<KEY>.log` (created `0600`) and returns its path.
    pub fn clear_log(&self, key: &str) -> io::Result<PathBuf> {
        self.ensure_dir()?;
        let path = self.log_path(key);
        private_file(&path, true)?;
        Ok(path)
    }

    /// The directory, `0700`: results and logs quote task text and code.
    fn ensure_dir(&self) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.root)?;
        std::fs::set_permissions(&self.root, Permissions::from_mode(0o700))
    }

    /// Temp file in the same directory, then `rename`.
    fn write_atomic(&self, dest: &Path, bytes: &[u8]) -> io::Result<()> {
        self.ensure_dir()?;
        let name = dest.file_name().unwrap_or_default().to_string_lossy();
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join(format!(".{name}.{}.{n}.tmp", std::process::id()));
        private_file(&tmp, true)
            .and_then(|mut f| f.write_all(bytes))
            .and_then(|()| std::fs::rename(&tmp, dest))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    }
}

/// Opens `path` for writing, created `0600`.
pub fn private_file(path: &Path, truncate: bool) -> io::Result<std::fs::File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(truncate)
        .append(!truncate)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(key: &str) -> AnalysisState {
        AnalysisState {
            key: key.into(),
            status: Status::Done,
            stage: Some(Stage::Deep),
            task_hash: Some("abc".into()),
            turns: 7,
            tokens_in: 10,
            tokens_out: 20,
            repos: vec![RepoMeta {
                name: "r".into(),
                branch: "main".into(),
                head: "deadbeef".into(),
                indexed: true,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn save_then_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().join("nested/analysis"));
        let st = state("ABC-1");
        store.save(&st).unwrap();
        assert_eq!(store.load("ABC-1"), Some(st));
    }

    #[test]
    fn load_all_skips_corrupt_json() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        store.save(&state("ABC-1")).unwrap();
        store.save(&state("ABC-2")).unwrap();
        std::fs::write(tmp.path().join("ABC-3.json"), "{not json").unwrap();
        let mut keys: Vec<_> = store.load_all().into_iter().map(|s| s.key).collect();
        keys.sort();
        assert_eq!(keys, ["ABC-1", "ABC-2"]);
    }

    #[test]
    fn write_result_is_atomic_and_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        store.write_result("ABC-1", "first").unwrap();
        store.write_result("ABC-1", "second").unwrap();
        assert_eq!(store.read_result("ABC-1").as_deref(), Some("second"));
        let names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["ABC-1.md"]);
    }

    #[test]
    fn concurrent_writes_to_same_key_do_not_collide() {
        let tmp = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::new(tmp.path().to_path_buf()));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for j in 0..25 {
                        let mut st = state("ABC-1");
                        st.turns = i * 100 + j;
                        store.save(&st).unwrap();
                        store.write_result("ABC-1", &format!("r{i}-{j}")).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(store.load("ABC-1").is_some());
        assert!(store.read_result("ABC-1").unwrap().starts_with('r'));
        let mut names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["ABC-1.json", "ABC-1.md"]);
    }

    #[test]
    fn dir_and_files_are_private() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("analysis");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, Permissions::from_mode(0o755)).unwrap();
        let store = Store::new(root.clone());
        store.save(&state("ABC-1")).unwrap();
        store.write_result("ABC-1", "r").unwrap();
        let log = store.clear_log("ABC-1").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        for p in [root.join("ABC-1.json"), root.join("ABC-1.md"), log.clone()] {
            assert_eq!(mode(&p), 0o600, "{}", p.display());
        }
        std::fs::write(&log, "old").unwrap();
        store.clear_log("ABC-1").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "");

        let fresh = Store::new(tmp.path().join("new/analysis"));
        fresh.clear_log("ABC-1").unwrap();
        assert_eq!(mode(&tmp.path().join("new/analysis")), 0o700);
    }

    #[test]
    fn missing_state_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().join("absent"));
        assert_eq!(store.load("ABC-1"), None);
        assert_eq!(store.read_result("ABC-1"), None);
        assert!(store.load_all().is_empty());
    }
}
