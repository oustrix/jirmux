//! A map by chat id kept in one JSON file, `0600`, read once.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::config::lock;

pub struct JsonMap<V> {
    path: PathBuf,
    all: Mutex<Option<HashMap<String, V>>>,
}

impl<V: Serialize + DeserializeOwned + Clone + PartialEq> JsonMap<V> {
    pub fn new(path: PathBuf) -> Self {
        JsonMap {
            path,
            all: Mutex::default(),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, V>) -> T) -> T {
        let mut all = lock(&self.all);
        let all = all.get_or_insert_with(|| {
            fs::read(&self.path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        });
        f(all)
    }

    pub fn get(&self, id: &str) -> Option<V> {
        self.with(|all| all.get(id).cloned())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.with(|all| all.contains_key(id))
    }

    /// Best effort: kept in memory even when the file cannot be written.
    pub fn put(&self, id: &str, value: &V) {
        self.with(|all| {
            if all.get(id) == Some(value) {
                return;
            }
            all.insert(id.to_string(), value.clone());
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
    fn keeps_values_across_maps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/map.json");
        JsonMap::new(path.clone()).put("c1", &7u64);
        let again = JsonMap::<u64>::new(path.clone());
        assert_eq!(again.get("c1"), Some(7));
        assert!(again.contains("c1"));
        assert!(!again.contains("c2"));
        let perms = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(perms & 0o777, 0o600);
        fs::write(&path, "{").unwrap();
        assert_eq!(JsonMap::<u64>::new(path).get("c1"), None);
    }
}
