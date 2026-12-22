//! The mode of each chat as jirmux last had it, with the transcript byte
//! before which recorded modes are older: Claude Code records a mode only
//! with the next message.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::config::lock;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedMode {
    pub mode: String,
    pub before_plan: String,
    /// Modes the transcript records past this byte are newer.
    pub since: u64,
}

/// One JSON file, `0600`, read once.
pub struct ModeStore {
    path: PathBuf,
    all: Mutex<Option<HashMap<String, SavedMode>>>,
}

impl ModeStore {
    pub fn new(path: PathBuf) -> Self {
        ModeStore {
            path,
            all: Mutex::default(),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, SavedMode>) -> T) -> T {
        let mut all = lock(&self.all);
        let all = all.get_or_insert_with(|| {
            fs::read(&self.path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        });
        f(all)
    }

    pub fn get(&self, id: &str) -> Option<SavedMode> {
        self.with(|all| all.get(id).cloned())
    }

    /// Best effort: a mode not saved is the transcript's after a restart.
    pub fn put(&self, id: &str, mode: &SavedMode) {
        self.with(|all| {
            if all.get(id) == Some(mode) {
                return;
            }
            all.insert(id.to_string(), mode.clone());
            let Ok(json) = serde_json::to_vec(all) else {
                return;
            };
            if let Some(dir) = self.path.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let tmp = self.path.with_extension("tmp");
            let written = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .and_then(|mut f| f.write_all(&json));
            if written.is_ok() {
                let _ = fs::rename(&tmp, &self.path);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keeps_modes_across_stores() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/modes.json");
        let m = SavedMode {
            mode: "manual".into(),
            before_plan: "manual".into(),
            since: 7,
        };
        ModeStore::new(path.clone()).put("c1", &m);
        let again = ModeStore::new(path.clone());
        assert_eq!(again.get("c1"), Some(m));
        assert_eq!(again.get("c2"), None);
        let perms = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(perms & 0o777, 0o600);
        fs::write(&path, "{").unwrap();
        assert_eq!(ModeStore::new(path).get("c1"), None);
    }
}
