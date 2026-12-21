use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;
use ts_rs::TS;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct SessionMeta {
    pub id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    /// The name given with `claude -n` or `/rename`.
    pub custom_title: Option<String>,
    /// The permission mode last recorded, as Claude Code spells it.
    pub mode: Option<String>,
    pub preview: Option<String>,
    pub last_activity: Option<String>,
    pub user_messages: u32,
}

const PREVIEW_MAX: usize = 200;

/// `~/.claude/projects`
pub fn projects_dir() -> PathBuf {
    crate::config::home_dir().join(".claude").join("projects")
}

/// Returns the text of a "meaningful" user message, if the record is one.
fn user_text(v: &serde_json::Value) -> Option<&str> {
    if v.get("type")?.as_str()? != "user"
        || v.get("isSidechain").and_then(|x| x.as_bool()) == Some(true)
    {
        return None;
    }
    if v.get("isMeta").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Array(items) => {
            if items
                .iter()
                .any(|i| i.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
            {
                return None;
            }
            items
                .iter()
                .find(|i| i.get("type").and_then(|t| t.as_str()) == Some("text"))?
                .get("text")?
                .as_str()?
        }
        _ => return None,
    };
    if text.trim_start().starts_with('<') || text.trim().is_empty() {
        return None;
    }
    Some(text)
}

/// Session id of a transcript: Claude Code names each file `<sessionId>.jsonl`,
/// and that is what `claude --resume` resolves. Records may carry another id
/// (a continued, forked or cleared session starts with its parent's records),
/// so `record_id` is used only when the stem is not a UUID.
fn session_id(path: &Path, record_id: Option<String>) -> Option<String> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty());
    match stem {
        Some(s) if uuid::Uuid::try_parse(&s).is_ok() => Some(s),
        stem => record_id.or(stem),
    }
}

pub fn parse_session_file(path: &Path) -> Option<SessionMeta> {
    let reader = BufReader::new(File::open(path).ok()?);
    let mut record_id: Option<String> = None;
    let mut cwd: Option<PathBuf> = None;
    let mut title = None;
    let mut custom_title = None;
    let mut mode = None;
    let mut preview: Option<String> = None;
    let mut last_activity: Option<String> = None;
    let mut user_messages = 0u32;
    // Lossy per-line decoding: invalid UTF-8 or JSON skips only that line;
    // an I/O error stops reading the file.
    for raw in reader.split(b'\n') {
        let Ok(raw) = raw else { break };
        let line = String::from_utf8_lossy(&raw);
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if record_id.is_none() {
            record_id = v
                .get("sessionId")
                .and_then(|x| x.as_str())
                .map(String::from);
        }
        if cwd.is_none() {
            cwd = v.get("cwd").and_then(|x| x.as_str()).map(PathBuf::from);
        }
        if let Some(ts) = v.get("timestamp").and_then(|x| x.as_str())
            && last_activity.as_deref().is_none_or(|l| ts > l)
        {
            last_activity = Some(ts.to_string());
        }
        if v.get("type").and_then(|x| x.as_str()) == Some("ai-title")
            && let Some(t) = v.get("aiTitle").and_then(|x| x.as_str())
        {
            title = Some(t.to_string());
        }
        if v.get("type").and_then(|x| x.as_str()) == Some("custom-title")
            && let Some(t) = v.get("customTitle").and_then(|x| x.as_str())
        {
            custom_title = Some(t.to_string());
        }
        if let Some(m) = v.get("permissionMode").and_then(|x| x.as_str()) {
            mode = Some(m.to_string());
        }
        if let Some(text) = user_text(&v) {
            user_messages += 1;
            if preview.is_none() {
                preview = Some(text.trim().chars().take(PREVIEW_MAX).collect());
            }
        }
    }
    Some(SessionMeta {
        id: session_id(path, record_id)?,
        cwd: cwd?,
        title,
        custom_title,
        mode,
        preview,
        last_activity,
        user_messages,
    })
}

/// What a chat of task `key` is called. A custom title that starts with the
/// key is skipped: jirmux used to name every session of a task the same.
pub fn chat_title(meta: &SessionMeta, key: &str) -> Option<String> {
    let custom = meta.custom_title.as_ref().filter(|t| {
        t.strip_prefix(key)
            .is_none_or(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
    });
    meta.title
        .as_ref()
        .or(custom)
        .or(meta.preview.as_ref())
        .cloned()
}

/// The worktrees root with its derived forms, computed once: the root as
/// given plus its canonical form (when different), and the encoded
/// project-dir name prefix of each.
pub struct WorktreeRoot {
    pub path: PathBuf,
    forms: Vec<PathBuf>,
    prefixes: Vec<String>,
}

impl WorktreeRoot {
    pub fn new(path: PathBuf) -> Self {
        let mut forms = vec![path.clone()];
        if let Ok(c) = std::fs::canonicalize(&path)
            && c != path
        {
            forms.push(c);
        }
        let prefixes = forms.iter().map(|r| encode_project_name(r)).collect();
        WorktreeRoot {
            path,
            forms,
            prefixes,
        }
    }

    /// The task key of a cwd that is `<root>/KEY` or inside it.
    pub fn task_key(&self, cwd: &Path) -> Option<String> {
        let rel = self.forms.iter().find_map(|r| cwd.strip_prefix(r).ok())?;
        match rel.components().next()? {
            Component::Normal(key) => Some(key.to_string_lossy().into_owned()),
            _ => None,
        }
    }
}

/// Claude Code's project-dir name for a cwd: every non-alphanumeric char
/// (`/`, `.`, `_`, ...) becomes `-`; existing `-` stay.
pub fn encode_project_name(p: &Path) -> String {
    p.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `(KEY, repo)` when `cwd` is `<root>/KEY/repo[/...]` for any of `roots`; component-wise.
pub fn link(cwd: &Path, roots: &[PathBuf]) -> Option<(String, String)> {
    let rel = roots.iter().find_map(|r| cwd.strip_prefix(r).ok())?;
    let mut it = rel.components();
    let (Component::Normal(key), Component::Normal(repo)) = (it.next()?, it.next()?) else {
        return None;
    };
    Some((
        key.to_string_lossy().into_owned(),
        repo.to_string_lossy().into_owned(),
    ))
}

/// (mtime, size) of a session file.
pub type Stamp = (SystemTime, u64);
type CacheEntry = (SystemTime, u64, Option<SessionMeta>);

#[derive(Default)]
pub struct SessionIndex {
    cache: HashMap<PathBuf, CacheEntry>,
}

/// Result of scanning the disk without holding the index: every live session
/// file, plus the entries that had to be (re)parsed.
pub struct Scan {
    seen: HashSet<PathBuf>,
    parsed: Vec<(PathBuf, CacheEntry)>,
}

/// Re-reads only files whose stamp (mtime/size) differs from `stamps`.
/// Only project dirs whose name starts with the encoded worktrees root
/// are scanned (sessions elsewhere are never shown anyway).
pub fn scan(projects_dir: &Path, root: &WorktreeRoot, stamps: &HashMap<PathBuf, Stamp>) -> Scan {
    let mut out = Scan {
        seen: HashSet::new(),
        parsed: Vec::new(),
    };
    let Ok(dirs) = std::fs::read_dir(projects_dir) else {
        return out;
    };
    for d in dirs.flatten() {
        let name = d.file_name().to_string_lossy().into_owned();
        if !root.prefixes.iter().any(|p| name.starts_with(p.as_str())) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(d.path()) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(md) = f.metadata() else { continue };
            if !md.is_file() {
                continue;
            }
            let stamp = (md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len());
            if stamps.get(&p) != Some(&stamp) {
                let meta = parse_session_file(&p);
                out.parsed.push((p.clone(), (stamp.0, stamp.1, meta)));
            }
            out.seen.insert(p);
        }
    }
    out
}

impl SessionIndex {
    /// Current (mtime, size) of every cached file; a cheap snapshot to take
    /// under the lock before `scan`.
    pub fn stamps(&self) -> HashMap<PathBuf, Stamp> {
        self.cache
            .iter()
            .map(|(p, (m, s, _))| (p.clone(), (*m, *s)))
            .collect()
    }

    /// Merges a scan; returns whether anything was inserted, re-parsed or removed.
    pub fn apply(&mut self, scan: Scan) -> bool {
        let mut changed = !scan.parsed.is_empty();
        self.cache.extend(scan.parsed);
        let before = self.cache.len();
        self.cache.retain(|p, _| scan.seen.contains(p));
        changed |= self.cache.len() != before;
        changed
    }

    /// Scan + apply in one step (holds `&mut self` throughout).
    pub fn refresh(&mut self, projects_dir: &Path, root: &WorktreeRoot) -> bool {
        let scan = scan(projects_dir, root, &self.stamps());
        self.apply(scan)
    }

    pub fn find_session(&self, id: &str) -> Option<&SessionMeta> {
        self.cache
            .values()
            .filter_map(|(_, _, m)| m.as_ref())
            .find(|m| m.id == id)
    }

    /// The transcript of a session.
    pub fn path_of(&self, id: &str) -> Option<PathBuf> {
        self.cache
            .iter()
            .find(|(_, (_, _, m))| m.as_ref().is_some_and(|m| m.id == id))
            .map(|(p, _)| p.clone())
    }

    /// Every chat of a task, newest first; one whose folder is gone can still
    /// be read.
    pub fn chats(&self, key: &str, root: &WorktreeRoot) -> Vec<SessionMeta> {
        let mut out: Vec<SessionMeta> = self
            .cache
            .values()
            .filter_map(|(_, _, m)| m.as_ref())
            .filter(|m| root.task_key(&m.cwd).as_deref() == Some(key))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.last_activity
                .cmp(&a.last_activity)
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn for_task(&self, key: &str, root: &WorktreeRoot) -> Vec<(String, Vec<SessionMeta>)> {
        let worktrees_root = &root.path;
        let mut groups: HashMap<String, Vec<SessionMeta>> = HashMap::new();
        if let Ok(rd) = std::fs::read_dir(worktrees_root.join(key)) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    groups
                        .entry(e.file_name().to_string_lossy().into_owned())
                        .or_default();
                }
            }
        }
        for (_, _, meta) in self.cache.values() {
            let Some(m) = meta else { continue };
            let Some((k, repo)) = link(&m.cwd, &root.forms) else {
                continue;
            };
            if k == key && worktrees_root.join(key).join(&repo).is_dir() {
                groups.entry(repo).or_default().push(m.clone());
            }
        }
        // Newest first; sessions without activity sort last.
        let newest_first = |a: &Option<String>, b: &Option<String>| b.cmp(a);
        let mut out: Vec<_> = groups.into_iter().collect();
        for (_, v) in out.iter_mut() {
            v.sort_by(|a, b| {
                newest_first(&a.last_activity, &b.last_activity).then_with(|| a.id.cmp(&b.id))
            });
        }
        let latest = |v: &Vec<SessionMeta>| v.first().and_then(|s| s.last_activity.clone());
        out.sort_by(|a, b| newest_first(&latest(&a.1), &latest(&b.1)).then_with(|| a.0.cmp(&b.0)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, content).unwrap();
        p
    }

    const FIXTURE: &str = r#"{"type":"user","sessionId":"s1","cwd":"/w/K/r","timestamp":"2026-01-01T10:00:00.000Z","isSidechain":false,"message":{"content":"<command-name>/clear</command-name>"}}
{"type":"ai-title","aiTitle":"Старое"}
{"type":"user","sessionId":"s1","cwd":"/w/K/r","timestamp":"2026-01-01T10:01:00.000Z","message":{"content":"Почини удаление комментария"}}
{"type":"user","sessionId":"s1","timestamp":"2026-01-01T10:02:00.000Z","message":{"content":[{"type":"tool_result","content":"x"}]}}
{"type":"user","sessionId":"s1","timestamp":"2026-01-01T10:03:00.000Z","message":{"content":[{"type":"text","text":"ещё"}]}}
{"type":"ai-title","aiTitle":"Удаление комментария"}
"#;

    #[test]
    fn parses_title_preview_and_counts() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "s1.jsonl", FIXTURE);
        let m = parse_session_file(&p).unwrap();
        assert_eq!(m.id, "s1");
        assert_eq!(m.cwd, PathBuf::from("/w/K/r"));
        assert_eq!(m.title.as_deref(), Some("Удаление комментария"));
        assert_eq!(m.preview.as_deref(), Some("Почини удаление комментария"));
        assert_eq!(m.user_messages, 2);
        assert_eq!(m.last_activity.as_deref(), Some("2026-01-01T10:03:00.000Z"));
    }

    #[test]
    fn tolerates_truncated_and_garbage_lines() {
        let d = tempfile::tempdir().unwrap();
        let content = format!("not json\n{FIXTURE}{{\"type\":\"user\",\"mess");
        let p = write(d.path(), "s1.jsonl", &content);
        let m = parse_session_file(&p).unwrap();
        assert_eq!(m.title.as_deref(), Some("Удаление комментария"));
        assert_eq!(m.user_messages, 2);
        assert_eq!(m.last_activity.as_deref(), Some("2026-01-01T10:03:00.000Z"));
    }

    #[test]
    fn ignores_meta_user_records() {
        let d = tempfile::tempdir().unwrap();
        let content = concat!(
            "{\"type\":\"user\",\"sessionId\":\"m\",\"cwd\":\"/w/K/r\",\"isMeta\":true,\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Base directory for this skill: /x\"}]}}\n",
            "{\"type\":\"user\",\"sessionId\":\"m\",\"cwd\":\"/w/K/r\",\"timestamp\":\"2026-01-01T00:01:00Z\",\"message\":{\"content\":\"Настоящее\"}}\n",
        );
        let p = write(d.path(), "m.jsonl", content);
        let m = parse_session_file(&p).unwrap();
        assert_eq!(m.preview.as_deref(), Some("Настоящее"));
        assert_eq!(m.user_messages, 1);
    }

    const CHILD: &str = "3d5c7074-0000-4000-8000-000000000001";
    const PARENT: &str = "fe673c13-0000-4000-8000-000000000002";

    #[test]
    fn id_is_uuid_file_stem_not_parent_record_id() {
        let d = tempfile::tempdir().unwrap();
        let content = format!(
            "{{\"type\":\"derived-from\",\"sessionId\":\"{PARENT}\",\"via\":\"clear\"}}\n{}{}",
            session_line(PARENT, Path::new("/w/K/r"), "2026-01-01T00:00:00Z"),
            session_line(CHILD, Path::new("/w/K/r"), "2026-01-01T00:01:00Z"),
        );
        let p = write(d.path(), &format!("{CHILD}.jsonl"), &content);
        assert_eq!(parse_session_file(&p).unwrap().id, CHILD);
    }

    #[test]
    fn uuid_stem_without_record_id() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            d.path(),
            &format!("{CHILD}.jsonl"),
            "{\"type\":\"user\",\"cwd\":\"/w/K/r\",\"message\":{\"content\":\"hi\"}}\n",
        );
        assert_eq!(parse_session_file(&p).unwrap().id, CHILD);
    }

    #[test]
    fn non_uuid_stem_falls_back_to_record_id_then_stem() {
        let d = tempfile::tempdir().unwrap();
        let with_id = write(
            d.path(),
            "renamed.jsonl",
            &session_line(PARENT, Path::new("/w/K/r"), "2026-01-01T00:00:00Z"),
        );
        assert_eq!(parse_session_file(&with_id).unwrap().id, PARENT);
        let without = write(
            d.path(),
            "plain.jsonl",
            "{\"type\":\"user\",\"cwd\":\"/w/K/r\",\"message\":{\"content\":\"hi\"}}\n",
        );
        assert_eq!(parse_session_file(&without).unwrap().id, "plain");
    }

    #[test]
    fn derived_and_parent_sessions_are_found_separately() {
        let d = tempfile::tempdir().unwrap();
        let cwd = Path::new("/w/K/r");
        let proj = d.path().join("proj");
        let pd = proj.join(encode_project_name(cwd));
        write(
            &pd,
            &format!("{PARENT}.jsonl"),
            &session_line(PARENT, cwd, "2026-01-01T00:00:00Z"),
        );
        let child = write(
            &pd,
            &format!("{CHILD}.jsonl"),
            &(session_line(PARENT, cwd, "2026-01-01T00:00:00Z")
                + &session_line(CHILD, cwd, "2026-01-02T00:00:00Z")),
        );
        let mut idx = SessionIndex::default();
        idx.refresh(&proj, &WorktreeRoot::new(PathBuf::from("/w")));
        assert_eq!(idx.find_session(CHILD).unwrap().user_messages, 2);
        assert_eq!(idx.find_session(PARENT).unwrap().user_messages, 1);
        let ids: HashSet<&str> = idx
            .cache
            .values()
            .filter_map(|(_, _, m)| m.as_ref().map(|m| m.id.as_str()))
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(idx.cache.contains_key(&child));
    }

    #[test]
    fn no_cwd_returns_none() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            d.path(),
            "s.jsonl",
            "{\"type\":\"ai-title\",\"aiTitle\":\"x\"}\n",
        );
        assert!(parse_session_file(&p).is_none());
    }

    #[test]
    fn link_basic() {
        let root = [PathBuf::from("/r")];
        assert_eq!(
            link(Path::new("/r/ALFAIAAS-6675/iaas-frontend-go-api"), &root),
            Some(("ALFAIAAS-6675".into(), "iaas-frontend-go-api".into()))
        );
    }

    #[test]
    fn link_includes_subdirectories() {
        let root = [PathBuf::from("/r")];
        assert_eq!(
            link(
                Path::new("/r/ALFAIAAS-6675/iaas-frontend-go-api/internal/api"),
                &root
            ),
            Some(("ALFAIAAS-6675".into(), "iaas-frontend-go-api".into()))
        );
    }

    fn session_line(id: &str, cwd: &Path, ts: &str) -> String {
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{id}\",\"cwd\":{},\"timestamp\":\"{ts}\",\"message\":{{\"content\":\"hi\"}}}}\n",
            serde_json::to_string(&cwd.to_string_lossy()).unwrap()
        )
    }

    #[test]
    fn link_is_component_wise() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("wt");
        let other = root.join("ALFAIAAS-66750/x");
        fs::create_dir_all(&other).unwrap();
        let proj = d.path().join("proj");
        let pd = proj.join(encode_project_name(&other));
        write(
            &pd,
            "a.jsonl",
            &session_line("a", &other, "2026-01-01T00:00:00Z"),
        );
        let mut idx = SessionIndex::default();
        idx.refresh(&proj, &WorktreeRoot::new(root.clone()));
        assert!(
            idx.for_task("ALFAIAAS-6675", &WorktreeRoot::new(root.clone()))
                .is_empty()
        );
        let roots = [root.clone()];
        assert_eq!(link(&root.join("ALFAIAAS-6675"), &roots), None);
        assert_eq!(link(Path::new("/elsewhere"), &roots), None);
    }

    #[test]
    fn task_key_of_worktree_cwd() {
        let root = WorktreeRoot::new(PathBuf::from("/r"));
        assert_eq!(
            root.task_key(Path::new("/r/ALFAIAAS-1/repo/sub")),
            Some("ALFAIAAS-1".to_string())
        );
        assert_eq!(root.task_key(Path::new("/elsewhere/K/repo")), None);
    }

    #[test]
    fn for_task_groups_and_hides_deleted_worktrees() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("wt");
        let (r1, r2, empty) = (
            root.join("K-1/r1"),
            root.join("K-1/r2"),
            root.join("K-1/empty"),
        );
        let gone = root.join("K-1/gone");
        for p in [&r1, &r2, &empty] {
            fs::create_dir_all(p).unwrap();
        }
        let proj = d.path().join("proj");
        let pd = proj.join(encode_project_name(&r1));
        write(
            &pd,
            "a.jsonl",
            &session_line("a", &r1, "2026-01-01T00:00:00Z"),
        );
        write(
            &pd,
            "b.jsonl",
            &session_line("b", &r2, "2026-01-03T00:00:00Z"),
        );
        write(
            &pd,
            "c.jsonl",
            &session_line("c", &r2.join("sub"), "2026-01-02T00:00:00Z"),
        );
        write(
            &pd,
            "d.jsonl",
            &session_line("d", &gone, "2026-01-09T00:00:00Z"),
        );
        let mut idx = SessionIndex::default();
        idx.refresh(&proj, &WorktreeRoot::new(root.clone()));
        let g = idx.for_task("K-1", &WorktreeRoot::new(root.clone()));
        let names: Vec<&str> = g.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(names, vec!["r2", "r1", "empty"]);
        let ids: Vec<&str> = g[0].1.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c"]);
        assert!(g[2].1.is_empty());
    }

    #[test]
    fn refresh_reparses_only_changed() {
        let d = tempfile::tempdir().unwrap();
        let cwd = Path::new("/w/K/r");
        let wr = WorktreeRoot::new(PathBuf::from("/w"));
        let proj = d.path().join("proj");
        let pd = proj.join(encode_project_name(cwd));
        let a = write(
            &pd,
            "a.jsonl",
            &session_line("a", cwd, "2026-01-01T00:00:00Z"),
        );
        let b = write(
            &pd,
            "b.jsonl",
            &session_line("b", cwd, "2026-01-01T00:00:00Z"),
        );
        let mut idx = SessionIndex::default();
        assert!(idx.refresh(&proj, &wr));
        assert!(!idx.refresh(&proj, &wr));
        let before_b = idx.cache.get(&b).unwrap().clone();
        let mut f = fs::OpenOptions::new().append(true).open(&a).unwrap();
        f.write_all(session_line("a", cwd, "2026-02-02T00:00:00Z").as_bytes())
            .unwrap();
        drop(f);
        assert!(idx.refresh(&proj, &wr));
        let ma = idx.cache.get(&a).unwrap().2.clone().unwrap();
        assert_eq!(ma.user_messages, 2);
        assert_eq!(ma.last_activity.as_deref(), Some("2026-02-02T00:00:00Z"));
        assert_eq!(idx.cache.get(&b).unwrap(), &before_b);
        fs::remove_file(&b).unwrap();
        assert!(idx.refresh(&proj, &wr));
        assert!(!idx.refresh(&proj, &wr));
        assert!(!idx.cache.contains_key(&b));
    }

    #[test]
    fn refresh_skips_foreign_project_dirs() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("wt");
        let mine = root.join("K-1/r");
        fs::create_dir_all(&mine).unwrap();
        let proj = d.path().join("proj");
        let good = write(
            &proj.join(encode_project_name(&mine)),
            "a.jsonl",
            &session_line("a", &mine, "2026-01-01T00:00:00Z"),
        );
        let foreign = write(
            &proj.join("-Users-x-other"),
            "b.jsonl",
            &session_line("b", &mine, "2026-01-01T00:00:00Z"),
        );
        let mut idx = SessionIndex::default();
        idx.refresh(&proj, &WorktreeRoot::new(root.clone()));
        assert!(idx.cache.contains_key(&good));
        assert!(!idx.cache.contains_key(&foreign));
    }

    #[test]
    fn encodes_dots_and_slashes() {
        assert_eq!(
            encode_project_name(Path::new("/Users/a.b/.jirmux/worktrees")),
            "-Users-a-b--jirmux-worktrees"
        );
    }

    #[test]
    fn links_task_folder_itself() {
        let root = WorktreeRoot::new(PathBuf::from("/r"));
        assert_eq!(root.task_key(Path::new("/r/K-1")), Some("K-1".into()));
        assert_eq!(root.task_key(Path::new("/r/K-10")), Some("K-10".into()));
        assert_eq!(root.task_key(Path::new("/r")), None);
    }

    #[test]
    fn chats_are_flat_newest_first_with_deleted_folders() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("wt");
        let task = root.join("K-1");
        fs::create_dir_all(task.join("r1")).unwrap();
        let proj = d.path().join("proj");
        let pd = proj.join(encode_project_name(&task));
        for (id, cwd, ts) in [
            ("a", task.clone(), "2026-01-01T00:00:00Z"),
            ("b", task.join("r1"), "2026-01-03T00:00:00Z"),
            ("c", task.join("gone"), "2026-01-02T00:00:00Z"),
            ("x", root.join("K-10"), "2026-01-09T00:00:00Z"),
        ] {
            write(&pd, &format!("{id}.jsonl"), &session_line(id, &cwd, ts));
        }
        let wr = WorktreeRoot::new(root);
        let mut idx = SessionIndex::default();
        idx.refresh(&proj, &wr);
        let ids: Vec<String> = idx.chats("K-1", &wr).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["b", "c", "a"]);
        assert_eq!(idx.path_of("a"), Some(pd.join("a.jsonl")));
        assert_eq!(idx.path_of("nope"), None);
    }

    fn meta(extra: &str) -> SessionMeta {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            d.path(),
            "s.jsonl",
            &format!("{}{extra}", session_line("s", Path::new("/w/K-1/r"), "t")),
        );
        parse_session_file(&p).unwrap()
    }

    #[test]
    fn title_skips_custom_title_with_task_key() {
        let custom = |t: &str| format!("{{\"type\":\"custom-title\",\"customTitle\":\"{t}\"}}\n");
        let title = |extra: &str| chat_title(&meta(extra), "K-1");
        assert_eq!(title("").as_deref(), Some("hi"));
        assert_eq!(title(&custom("K-1 Fix it")).as_deref(), Some("hi"));
        assert_eq!(title(&custom("K-10 other")).as_deref(), Some("K-10 other"));
        assert_eq!(title(&custom("My chat")).as_deref(), Some("My chat"));
        let ai = custom("My chat") + "{\"type\":\"ai-title\",\"aiTitle\":\"Quota\"}\n";
        assert_eq!(title(&ai).as_deref(), Some("Quota"));
    }

    #[test]
    fn last_mode_wins() {
        assert_eq!(meta("").mode, None);
        let m = meta(concat!(
            "{\"type\":\"permission-mode\",\"permissionMode\":\"auto\"}\n",
            "{\"type\":\"user\",\"permissionMode\":\"plan\",\"message\":{\"content\":\"x\"}}\n",
        ));
        assert_eq!(m.mode.as_deref(), Some("plan"));
    }
}
