//! A map by chat id kept in one JSON file, `0600`, read once.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::analysis::store::write_atomic;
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

    /// Fails when there is a file that cannot be read, and leaves it as it is.
    /// Without this check such a file counts as an empty map.
    pub fn check(&self) -> io::Result<()> {
        let mut all = lock(&self.all);
        if all.is_none() {
            *all = Some(match fs::read(&self.path) {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
                Err(e) => return Err(e),
            });
        }
        Ok(())
    }

    /// What was read is read again next time.
    pub fn forget(&self) {
        *lock(&self.all) = None;
    }

    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, V>) -> T) -> T {
        let mut all = lock(&self.all);
        let all = all.get_or_insert_with(|| {
            let Ok(bytes) = fs::read(&self.path) else {
                return HashMap::new();
            };
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                // Set aside: the next `put` would write over what it held.
                let _ = fs::rename(&self.path, self.path.with_extension("bad"));
                HashMap::new()
            })
        });
        f(all)
    }

    pub fn get(&self, id: &str) -> Option<V> {
        self.with(|all| all.get(id).cloned())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.with(|all| all.contains_key(id))
    }

    /// Keeps the items whose id is not in the map.
    pub fn retain_absent<T>(&self, items: &mut Vec<T>, id: impl Fn(&T) -> &str) {
        self.with(|all| items.retain(|t| !all.contains_key(id(t))));
    }

    /// Changes the value only once the file holds it.
    pub fn put(&self, id: &str, value: &V) -> io::Result<()> {
        self.with(|all| {
            if all.get(id) == Some(value) {
                return Ok(());
            }
            let mut next = all.clone();
            next.insert(id.to_string(), value.clone());
            let json = serde_json::to_vec(&next).map_err(io::Error::other)?;
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?;
            }
            write_atomic(&self.path, &json)?;
            *all = next;
            Ok(())
        })
    }
}

/// The rules allowed in each chat, as Claude Code's settings write them.
pub type RuleStore = JsonMap<Vec<String>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_checked_map_keeps_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.json");
        assert!(JsonMap::<u64>::new(path.clone()).check().is_ok());
        fs::write(&path, "{").unwrap();
        let map = JsonMap::<u64>::new(path.clone());
        assert!(map.check().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        // Mended by hand: read without a restart.
        fs::write(&path, r#"{"c1":7}"#).unwrap();
        map.check().unwrap();
        assert_eq!(map.get("c1"), Some(7));
        // There, but not a file.
        assert!(JsonMap::<u64>::new(dir.path().into()).check().is_err());
    }

    #[test]
    fn keeps_values_across_maps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/map.json");
        JsonMap::new(path.clone()).put("c1", &7u64).unwrap();
        let mut ids = vec!["c1", "c2"];
        JsonMap::<u64>::new(path.clone()).retain_absent(&mut ids, |s| s);
        assert_eq!(ids, ["c2"]);
        let again = JsonMap::<u64>::new(path.clone());
        assert_eq!(again.get("c1"), Some(7));
        assert!(again.contains("c1"));
        assert!(!again.contains("c2"));
        let perms = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(perms & 0o777, 0o600);
        fs::write(&path, "{").unwrap();
        let broken = JsonMap::<u64>::new(path.clone());
        assert_eq!(broken.get("c1"), None);
        assert_eq!(fs::read_to_string(path.with_extension("bad")).unwrap(), "{");
        fs::write(&path, "{").unwrap();
        let blocked = JsonMap::<u64>::new(path.join("x"));
        assert!(blocked.put("c1", &1).is_err());
        assert!(!blocked.contains("c1"));
        assert_eq!(JsonMap::<u64>::new(path).get("c1"), None);
    }
}
