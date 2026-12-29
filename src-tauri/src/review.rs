//! What a task's branch changes: the files, and the lines of one file. Git is
//! only read, and nothing in the checkout is written, its index included.

use crate::chat::diff::{Diff, Hunk};
use crate::git::{git, line, stdout};
use crate::worktree;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;
use ts_rs::TS;

/// The empty tree: what a first commit is compared with.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// A file whose diff is larger is shown without the unchanged parts.
const WHOLE_FILE_MAX: usize = 1024 * 1024;
const DIFF_MAX: usize = 2 * 1024 * 1024;
/// A larger untracked file is not read to count its lines.
const COUNT_MAX: u64 = 1024 * 1024;
const FILES_MAX: usize = 2000;
const COMMITS_MAX: &str = "--max-count=300";
/// Git looks for a NUL this far to tell a binary file.
const BINARY_PROBE: usize = 8000;

/// What to look at.
#[derive(Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Scope {
    /// Everything since the base branch, uncommitted changes included.
    Branch,
    Uncommitted,
    Commit {
        sha: String,
    },
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    /// New and not yet known to git.
    Untracked,
    /// Left by a merge or a rebase to be resolved.
    Conflict,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ChangedFile {
    pub path: String,
    /// Where a renamed file was.
    pub old_path: Option<String>,
    pub status: FileStatus,
    /// Lines; unknown for a binary or a very large new file.
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub binary: bool,
    /// Changes when the file on disk does.
    pub stamp: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct CommitInfo {
    pub sha: String,
    pub subject: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Changes {
    pub branch: String,
    /// The base branch, without `origin/`; `None` when none was found.
    pub base: Option<String>,
    /// Branches to choose the base from.
    pub bases: Vec<String>,
    /// The branch and its base have a common commit; without one there is only
    /// what is not committed.
    pub forked: bool,
    /// Since the base, newest first, merges left out.
    pub commits: Vec<CommitInfo>,
    /// The two sides of the diff: objects, `to` is `None` for the files on
    /// disk.
    pub from: String,
    pub to: Option<String>,
    pub files: Vec<ChangedFile>,
    /// Files were left out: there are too many.
    pub cut: bool,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct FileDiff {
    pub diff: Diff,
    pub binary: bool,
}

/// What a file on disk is now; both are empty when it is not there.
#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct FileId {
    /// As in `ChangedFile`, from before the content was read.
    pub stamp: String,
    /// Of the content: the same after the file was only written again.
    pub hash: String,
}

const DIFF: [&str; 7] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--submodule=short",
    "-M",
];

/// A path, whatever characters it has, as git's pathspec.
fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

/// Leaves out what is in a folder `path`. Not `<path>/`: that is a submodule
/// too, which is listed as a file.
fn inside(path: &str) -> String {
    let mut pattern = String::from(":(exclude,glob)");
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern + "/**"
}

pub(crate) fn is_object(id: &str) -> bool {
    (40..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Local branches and those of `origin`, as short names.
pub(crate) struct Branches {
    pub local: HashSet<String>,
    pub origin: HashSet<String>,
}

impl Branches {
    pub fn read(repo: &Path) -> Branches {
        let refs = line(repo, &["show-ref"]).unwrap_or_default();
        let named = |prefix: &str| {
            refs.lines()
                .filter_map(|l| l.split_once(' ')?.1.strip_prefix(prefix))
                .filter(|n| *n != "HEAD")
                .map(String::from)
                .collect()
        };
        Branches {
            local: named("refs/heads/"),
            origin: named("refs/remotes/origin/"),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.local.contains(name) || self.origin.contains(name)
    }
}

/// `refs/heads/x`, `refs/remotes/origin/x`, `remotes/origin/x` and `origin/x`
/// are all `x`.
fn short_name(name: &str) -> &str {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    let name = name.strip_prefix("refs/").unwrap_or(name);
    let name = name.strip_prefix("remotes/").unwrap_or(name);
    name.strip_prefix("origin/").unwrap_or(name)
}

/// What the reflog of `branch` says it was created from, while it remembers.
pub(crate) fn created_from(repo: &Path, branch: &str) -> Result<Option<String>, String> {
    let reflog = stdout(
        repo,
        &[
            "reflog",
            "show",
            "--no-show-signature",
            "--format=%gs",
            &format!("refs/heads/{branch}"),
            "--",
        ],
    )?;
    let reflog = String::from_utf8_lossy(&reflog);
    let created = reflog.trim().lines().last();
    let from = created.and_then(|l| l.split_once("Created from "));
    Ok(from.map(|(_, from)| short_name(from.trim()).to_string()))
}

/// The branch `branch` was made from: what its reflog says, else the default
/// one. Never `branch` itself, as after a checkout of `origin/<branch>`.
pub(crate) fn find_base(repo: &Path, branch: &str, all: &Branches) -> Option<String> {
    let fits = |name: &str| name != branch && all.has(name);
    created_from(repo, branch)
        .ok()
        .flatten()
        .filter(|n| fits(n))
        .or_else(|| worktree::default_branch_of(repo, fits))
}

/// The branch a stopped rebase will come back to; HEAD is detached until then.
fn rebased_branch(repo: &Path) -> Option<String> {
    ["rebase-merge/head-name", "rebase-apply/head-name"]
        .into_iter()
        .find_map(|name| {
            let path = line(repo, &["rev-parse", "--git-path", name])?;
            let head = fs::read_to_string(repo.join(path)).ok()?;
            head.trim().strip_prefix("refs/heads/").map(String::from)
        })
}

/// Where the branch left `base`. Of the local and the `origin` branch the
/// closer one counts: after a merge of a fresh `origin/<base>` the local one,
/// left behind, would bring other people's changes into the diff.
fn fork_point(repo: &Path, base: &str, all: &Branches) -> Option<String> {
    // A merge that is not committed yet is already on disk: count it as done.
    let merging = line(repo, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]);
    let of = |known: &HashSet<String>, prefix: &str| {
        known
            .contains(base)
            .then(|| {
                let base = format!("{prefix}{base}");
                let mut args = vec!["merge-base", &base, "HEAD"];
                args.extend(merging.as_deref());
                line(repo, &args)
            })
            .flatten()
    };
    let local = of(&all.local, "refs/heads/");
    let origin = of(&all.origin, "refs/remotes/origin/");
    match (local, origin) {
        (Some(l), Some(o)) => {
            let local_is_older = git(repo, &["merge-base", "--is-ancestor", &l, &o])
                .is_ok_and(|out| out.status.success());
            Some(if local_is_older { o } else { l })
        }
        (l, o) => l.or(o),
    }
}

fn commits_since(repo: &Path, from: &str) -> Vec<CommitInfo> {
    let range = format!("{from}..HEAD");
    let text = line(
        repo,
        &[
            "log",
            "--no-merges",
            "--no-show-signature",
            "--no-color",
            COMMITS_MAX,
            "--format=%H%x1f%s",
            &range,
            "--",
        ],
    )
    .unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (sha, subject) = l.split_once('\x1f')?;
            Some(CommitInfo {
                sha: sha.to_string(),
                subject: subject.to_string(),
            })
        })
        .collect()
}

/// Output of `diff --raw --numstat -z`: every raw record, then the counts.
/// Also the objects that binary files on disk have to be compared with: git
/// tells a file whose time alone changed like one that did change.
fn parse_files(
    out: &[u8],
    unmerged: &HashSet<String>,
) -> (Vec<ChangedFile>, HashMap<String, String>) {
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut unsure = HashMap::new();
    let mut fields = out
        .split(|b| *b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned());
    while let Some(field) = fields.next() {
        if let Some(record) = field.strip_prefix(':') {
            let letter = record.rsplit(' ').next().and_then(|s| s.chars().next());
            let Some(mut path) = fields.next() else { break };
            let mut old_path = None;
            let status = match letter {
                Some('A') => FileStatus::Added,
                Some('D') => FileStatus::Deleted,
                Some('R' | 'C') => {
                    let Some(new) = fields.next() else { break };
                    old_path = Some(std::mem::replace(&mut path, new));
                    FileStatus::Renamed
                }
                _ => FileStatus::Modified,
            };
            if files.iter().any(|f| f.path == path) {
                continue;
            }
            // `:<mode> <mode> <id> <id> M`; without the second id git is not
            // sure of the file on disk.
            let parts: Vec<&str> = record.split(' ').collect();
            if let [old_mode, mode, id, new_id, "M"] = parts[..]
                && old_mode == mode
                && new_id.bytes().all(|b| b == b'0')
            {
                unsure.insert(path.clone(), id.to_string());
            }
            files.push(ChangedFile {
                path,
                old_path,
                status,
                added: None,
                removed: None,
                binary: false,
                stamp: String::new(),
            });
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        // A rename has its two paths in fields of their own.
        let path = if path.is_empty() {
            fields.next();
            fields.next().unwrap_or_default()
        } else {
            path.to_string()
        };
        if let Some(f) = files.iter_mut().find(|f| f.path == path) {
            f.binary = added == "-";
            f.added = added.parse().ok();
            f.removed = removed.parse().ok();
        }
    }
    // Without counts only the file's time differs: the index, which is not
    // refreshed here, does not know that the content is the same. Binary files
    // never have any: see `is_blob`. A conflict may have none either:
    // changed here and deleted there.
    files.retain(|f| {
        f.status != FileStatus::Modified
            || f.binary
            || f.added.is_some()
            || unmerged.contains(&f.path)
    });
    for f in files.iter_mut().filter(|f| unmerged.contains(&f.path)) {
        f.status = FileStatus::Conflict;
        f.added = f.added.or(Some(0));
        f.removed = f.removed.or(Some(0));
    }
    let binary = |f: &&ChangedFile| f.binary && f.status == FileStatus::Modified;
    let binary: HashSet<&String> = files.iter().filter(binary).map(|f| &f.path).collect();
    unsure.retain(|p, _| binary.contains(p));
    (files, unsure)
}

fn hash_file(mut file: fs::File, hash: &mut impl Digest) -> std::io::Result<()> {
    let mut part = vec![0; 64 * 1024];
    loop {
        match file.read(&mut part)? {
            0 => return Ok(()),
            n => hash.update(&part[..n]),
        }
    }
}

/// Binary files that git keeps as they are on disk: no attribute has it convert
/// them, such as the filter of Git LFS. With `text=auto` it leaves binary files
/// alone. Text files may be among them. None when git cannot tell.
fn unfiltered(repo: &Path) -> HashSet<String> {
    let args = [
        "ls-files",
        "-z",
        "--",
        ":(top,attr:!filter !working-tree-encoding)",
        ":(top,exclude,attr:text)",
        ":(top,exclude,attr:eol=lf)",
        ":(top,exclude,attr:eol=crlf)",
        ":(top,exclude,attr:ident)",
    ];
    let files = stdout(repo, &args);
    let files = files.unwrap_or_default();
    let name = |f| String::from_utf8_lossy(f).into_owned();
    files.split(|b| *b == 0).map(name).collect()
}

/// The file on disk is the object `id` byte for byte.
fn is_blob(path: &Path, id: &str) -> bool {
    fn hashed<D: Digest>(path: &Path) -> std::io::Result<String> {
        let file = fs::File::open(path)?;
        let mut hash = D::new();
        hash.update(format!("blob {}\0", file.metadata()?.len()));
        hash_file(file, &mut hash)?;
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
    let hash = match id.len() {
        40 => hashed::<Sha1>(path),
        _ => hashed::<Sha256>(path),
    };
    hash.is_ok_and(|h| h == id)
}

/// Files left with a conflict: compared with a commit they look modified.
fn unmerged(repo: &Path) -> Result<HashSet<String>, String> {
    Ok(stdout(repo, &["ls-files", "--unmerged", "-z"])?
        .split(|b| *b == 0)
        .filter_map(|l| {
            String::from_utf8_lossy(l)
                .split_once('\t')
                .map(|p| p.1.into())
        })
        .collect())
}

/// Files git does not know and does not ignore, within `path` if given.
fn untracked(repo: &Path, path: Option<&str>) -> Result<Vec<String>, String> {
    let mut args = vec!["ls-files", "--others", "--exclude-standard", "-z", "--"];
    let only = path.map(literal);
    args.extend(only.as_deref());
    Ok(stdout(repo, &args)?
        .split(|b| *b == 0)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        // A folder is another repository.
        .filter(|p| !p.is_empty() && !p.ends_with('/'))
        .collect())
}

/// The first `max` bytes of a new file, or where a symlink leads, as git keeps
/// it. `None` for what cannot be read, such as a pipe.
fn new_content(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_symlink() {
        let target = fs::read_link(path).ok()?;
        return Some(target.to_string_lossy().into_owned().into_bytes());
    }
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(max).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_PROBE)].contains(&0)
}

/// Notes and archives of revmux in the repository: not a part of the work under
/// review, never listed.
const HIDDEN: &str = ".revmux/";

/// Code of dependencies, which the UI folds away.
fn is_foreign(path: &str) -> bool {
    Path::new(path)
        .parent()
        .is_some_and(|dir| dir.iter().any(|p| p == "vendor" || p == "node_modules"))
}

fn new_file(repo: &Path, path: String) -> ChangedFile {
    let full = repo.join(&path);
    let small = fs::symlink_metadata(&full).is_ok_and(|m| m.len() <= COUNT_MAX);
    let max = if small {
        COUNT_MAX
    } else {
        BINARY_PROBE as u64
    };
    let bytes = new_content(&full, max);
    let binary = bytes.as_deref().is_none_or(is_binary);
    let lines = bytes
        .filter(|_| small && !binary)
        .map(|b| String::from_utf8_lossy(&b).lines().count() as u32);
    ChangedFile {
        path,
        old_path: None,
        status: FileStatus::Untracked,
        added: lines,
        removed: lines.map(|_| 0),
        binary,
        stamp: String::new(),
    }
}

fn stamp(path: &Path) -> String {
    let Ok(m) = fs::symlink_metadata(path) else {
        return String::new();
    };
    // A submodule: its files change without a trace on the folder.
    if m.is_dir() {
        return submodule_head(path);
    }
    let changed = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    format!("{}-{}", changed.as_nanos(), m.len())
}

/// The commit a submodule is at. One without files, as in a new worktree, has
/// only what the index says; git run inside it would tell about the worktree.
fn submodule_head(path: &Path) -> String {
    let head = if path.join(".git").exists() {
        line(path, &["rev-parse", "HEAD"])
    } else {
        let (dir, name) = (path.parent(), path.file_name());
        dir.zip(name).and_then(|(dir, name)| {
            let entry = format!(":./{}", name.to_string_lossy());
            line(dir, &["rev-parse", "--verify", "--quiet", &entry])
        })
    };
    head.unwrap_or_default()
}

/// Tells whether a file has other content than before. `path` is from the UI:
/// one that leads out of the worktree is refused.
pub fn file_id(repo: &Path, path: &str) -> Result<FileId, String> {
    let outside = || format!("{path} is not in the repository");
    let plain = |c: Component| matches!(c, Component::Normal(_));
    if path.is_empty() || !Path::new(path).components().all(plain) {
        return Err(outside());
    }
    let full = repo.join(path);
    let Some(Ok(folder)) = full.parent().map(fs::canonicalize) else {
        return Ok(FileId::default());
    };
    if !folder.starts_with(fs::canonicalize(repo).map_err(|e| e.to_string())?) {
        return Err(outside());
    }
    let before = stamp(&full);
    let mut hash = Sha256::new();
    match fs::symlink_metadata(&full) {
        Err(_) => return Ok(FileId::default()),
        Ok(m) if m.is_symlink() => {
            let target = fs::read_link(&full).map_err(|e| e.to_string())?;
            hash.update(target.as_os_str().as_encoded_bytes());
        }
        Ok(m) if m.is_file() => {
            let file = fs::File::open(&full).map_err(|e| e.to_string())?;
            hash_file(file, &mut hash).map_err(|e| e.to_string())?;
        }
        Ok(m) if m.is_dir() => hash.update(&before),
        // A pipe is not read.
        Ok(_) => {}
    }
    // The stamp must be of the content that was read.
    if stamp(&full) != before {
        return Err(format!("{path} changes right now"));
    }
    let hash = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(FileId {
        stamp: before,
        hash,
    })
}

/// The changes of `scope` in a worktree. `base` is the user's choice of the
/// base branch; one that is gone is ignored.
pub fn changes(repo: &Path, scope: &Scope, base: Option<&str>) -> Result<Changes, String> {
    let all = Branches::read(repo);
    let (mut branch, head) = worktree::head_info(repo);
    if branch == worktree::DETACHED
        && let Some(rebased) = rebased_branch(repo)
    {
        branch = rebased;
    }
    let head = Some(head).filter(|h| !h.is_empty());
    let base = base
        .filter(|b| *b != branch && all.has(b))
        .map(String::from)
        .or_else(|| find_base(repo, &branch, &all));
    let fork = base.as_deref().and_then(|b| fork_point(repo, b, &all));
    let commits = fork
        .as_deref()
        .map(|f| commits_since(repo, f))
        .unwrap_or_default();

    let (from, to) = match scope {
        Scope::Uncommitted => (head.unwrap_or_else(|| EMPTY_TREE.into()), None),
        // Without a fork point only what is not committed can be told; the UI
        // says so and offers the bases.
        Scope::Branch => (
            fork.clone().or(head).unwrap_or_else(|| EMPTY_TREE.into()),
            None,
        ),
        Scope::Commit { sha } => {
            if !is_object(sha) {
                return Err(format!("invalid commit: {sha}"));
            }
            let verify =
                |rev: String| line(repo, &["rev-parse", "--verify", "--quiet", rev.as_str()]);
            let sha = verify(format!("{sha}^{{commit}}"))
                .ok_or_else(|| "This commit is gone".to_string())?;
            let parent = verify(format!("{sha}^1"));
            (parent.unwrap_or_else(|| EMPTY_TREE.into()), Some(sha))
        }
    };

    let mut args = DIFF.to_vec();
    args.extend(["--raw", "--no-abbrev", "--numstat", "-z", from.as_str()]);
    args.extend(to.as_deref());
    // Left out by git itself: a file moved there is then told as deleted.
    let hidden = format!(":(top,exclude,literal){HIDDEN}");
    args.extend(["--", hidden.as_str()]);
    let on_disk = to.is_none();
    let (diff, new, unmerged) = std::thread::scope(|s| {
        let new = s.spawn(|| on_disk.then(|| untracked(repo, None)).transpose());
        let unmerged = s.spawn(|| on_disk.then(|| unmerged(repo)).transpose());
        (
            stdout(repo, &args),
            new.join().expect("does not panic"),
            unmerged.join().expect("does not panic"),
        )
    });
    let mut new = new?.unwrap_or_default();
    let (mut files, unsure) = parse_files(&diff?, &unmerged?.unwrap_or_default());
    if on_disk {
        let mut touched = unsure;
        touched.retain(|p, id| is_blob(&repo.join(p), id));
        if !touched.is_empty() {
            let unfiltered = unfiltered(repo);
            files.retain(|f| !(touched.contains_key(&f.path) && unfiltered.contains(&f.path)));
        }
        // Taken out of the index but still on disk: it is there, not deleted.
        let there: HashSet<&String> = new.iter().collect();
        files.retain(|f| !there.contains(&f.path));
    }
    new.retain(|p| !p.starts_with(HIDDEN));
    let cut = files.len() + new.len() > FILES_MAX;
    if cut {
        // The task's own files must not give way to somebody else's.
        let own_files = files.iter().filter(|f| !is_foreign(&f.path)).count();
        let own_new = new.iter().filter(|p| !is_foreign(p)).count();
        files.sort_by_key(|f| is_foreign(&f.path));
        new.sort_by_key(|p| is_foreign(p));
        // Own files of both lists first, then what is left of the room.
        let keep_new = own_new.min(FILES_MAX - own_files.min(FILES_MAX));
        files.truncate(FILES_MAX - keep_new);
        new.truncate(FILES_MAX - files.len());
    }
    files.extend(new.into_iter().map(|p| new_file(repo, p)));
    if on_disk {
        for f in &mut files {
            f.stamp = stamp(&repo.join(&f.path));
        }
    }

    let bases: BTreeSet<&String> = all.local.union(&all.origin).collect();
    Ok(Changes {
        bases: bases
            .into_iter()
            .filter(|b| **b != branch)
            .cloned()
            .collect(),
        branch,
        base,
        forked: fork.is_some(),
        commits,
        from,
        to,
        files,
        cut,
    })
}

/// `12,3` or `12` of a hunk's header: first line and number of lines.
fn range(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// Start and length in the old file, then in the new one.
/// The first line and the number of lines, before and after.
pub(crate) fn hunk_header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let (old, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    Some((range(old)?, range(rest.split_once(" @@")?.0)?))
}

/// The lines of a patch; when a part of it is a rename, only of that part.
fn parse_patch(out: &str) -> FileDiff {
    let mut result = FileDiff::default();
    // Lines the current hunk still has: only so many are its own, whatever
    // they look like.
    let (mut old_left, mut new_left) = (0, 0);
    let mut renamed = false;
    for line in out.split_terminator('\n') {
        if old_left > 0 || new_left > 0 || line.starts_with('\\') {
            let Some(h) = result.diff.hunks.last_mut() else {
                continue;
            };
            match line.as_bytes().first() {
                Some(b'+') => new_left -= 1,
                Some(b'-') => old_left -= 1,
                Some(b'\\') => {}
                _ => {
                    old_left -= 1;
                    new_left -= 1;
                }
            }
            h.lines.push(line.to_string());
        } else if let Some(((old_start, old), (new_start, new))) = hunk_header(line) {
            (old_left, new_left) = (i64::from(old), i64::from(new));
            result.diff.hunks.push(Hunk {
                old_start: Some(old_start),
                new_start: Some(new_start),
                lines: Vec::new(),
            });
        } else if line.starts_with("Binary files ") {
            result.binary = true;
        } else if line.starts_with("rename from ") {
            result = FileDiff::default();
            renamed = true;
        } else if renamed && line.starts_with("diff --git ") {
            break;
        }
    }
    result
}

/// Every line changed from `from` to `HEAD`, without context and renames. The
/// names have `a/` and `b/` before them whatever the user set, and are quoted
/// only when they hold what a line cannot.
pub(crate) fn patch_since(repo: &Path, from: &str) -> Result<String, String> {
    if !is_object(from) {
        return Err("invalid commit".to_string());
    }
    let mut args = vec!["-c", "core.quotePath=false"];
    args.extend(DIFF);
    args.extend(["--no-renames", "--unified=0", "--inter-hunk-context=0"]);
    args.extend(["--src-prefix=a/", "--dst-prefix=b/", from, "HEAD", "--"]);
    let out = stdout(repo, &args)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The lines of one file between `from` and `to` of `Changes`: the whole file
/// unless it is very large.
pub fn file_diff(
    repo: &Path,
    from: &str,
    to: Option<&str>,
    path: &str,
    old_path: Option<&str>,
) -> Result<FileDiff, String> {
    if !is_object(from) || to.is_some_and(|t| !is_object(t)) {
        return Err("invalid commit".to_string());
    }
    // Git lists it, so the path does not lead out of the worktree.
    if to.is_none() && untracked(repo, Some(path))?.iter().any(|p| p == path) {
        let bytes = new_content(&repo.join(path), DIFF_MAX as u64 + 1);
        let Some(bytes) = bytes.filter(|b| !is_binary(b)) else {
            return Ok(FileDiff {
                binary: true,
                ..FileDiff::default()
            });
        };
        let text = String::from_utf8_lossy(&bytes);
        return Ok(FileDiff {
            diff: Diff::created(&text).cut(DIFF_MAX),
            binary: false,
        });
    }
    // A path is also everything under a folder of that name, which is there
    // when a file became a folder. A renamed file may itself have gone there.
    let paths = match old_path {
        Some(old) => [literal(old), literal(path)],
        None => [literal(path), inside(path)],
    };
    let patch = |context: &str| {
        let mut args = DIFF.to_vec();
        args.extend(["--patch", context, from]);
        args.extend(to);
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        stdout(repo, &args)
    };
    let mut out = patch("--unified=1000000")?;
    if out.len() > WHOLE_FILE_MAX {
        out = patch("--unified=3")?;
    }
    let mut result = parse_patch(&String::from_utf8_lossy(&out));
    result.diff = result.diff.cut(DIFF_MAX);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git as run;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::Duration;
    use tempfile::TempDir;

    fn write(dir: &Path, name: &str, text: &str) {
        let p = dir.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn commit(dir: &Path, msg: &str) -> String {
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-qm", msg]);
        run(dir, &["rev-parse", "HEAD"])
    }

    /// `master` with a few files, and the branch `K-1` made from it.
    fn fixture() -> TempDir {
        let t = TempDir::new().unwrap();
        let d = t.path();
        run(d, &["init", "-q", "-b", "master"]);
        write(d, "a.go", "one\ntwo\nthree\n");
        write(d, "old name.go", "1\n2\n3\n4\n5\n6\n7\n8\n");
        write(d, "gone.go", "x\n");
        commit(d, "init");
        run(d, &["checkout", "-q", "-b", "K-1", "refs/heads/master"]);
        t
    }

    fn whole(d: &Path) -> Changes {
        changes(d, &Scope::Branch, None).unwrap()
    }

    fn file<'a>(c: &'a Changes, path: &str) -> &'a ChangedFile {
        c.files.iter().find(|f| f.path == path).unwrap()
    }

    fn paths(c: &Changes) -> Vec<&str> {
        c.files.iter().map(|f| f.path.as_str()).collect()
    }

    fn lines(d: &Path, c: &Changes, path: &str) -> Vec<String> {
        let f = file(c, path);
        let r = file_diff(d, &c.from, c.to.as_deref(), path, f.old_path.as_deref()).unwrap();
        r.diff.hunks.into_iter().flat_map(|h| h.lines).collect()
    }

    #[test]
    fn whole_branch_has_every_kind_of_change() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "one\n2\nthree\n");
        run(d, &["mv", "old name.go", "новое \"имя\".go"]);
        run(d, &["rm", "-q", "gone.go"]);
        fs::write(d.join("pic.png"), [0u8, 1, 2]).unwrap();
        commit(d, "work");
        write(d, "new/x.go", "n\nm");
        fs::write(d.join("raw.bin"), [0u8, 1]).unwrap();

        let c = whole(d);
        assert_eq!(
            (c.branch.as_str(), c.base.as_deref()),
            ("K-1", Some("master"))
        );
        assert_eq!(c.bases, ["master"]);
        assert_eq!(c.commits.len(), 1);
        assert_eq!(c.commits[0].subject, "work");
        let a = file(&c, "a.go");
        assert_eq!(
            (a.status, a.added, a.removed),
            (FileStatus::Modified, Some(1), Some(1))
        );
        let r = file(&c, "новое \"имя\".go");
        assert_eq!(r.status, FileStatus::Renamed);
        assert_eq!(r.old_path.as_deref(), Some("old name.go"));
        assert_eq!(file(&c, "gone.go").status, FileStatus::Deleted);
        assert!(file(&c, "pic.png").binary);
        let n = file(&c, "new/x.go");
        assert_eq!((n.status, n.added), (FileStatus::Untracked, Some(2)));
        assert!(file(&c, "raw.bin").binary);

        // The whole file, not only the lines around the change.
        assert_eq!(lines(d, &c, "a.go"), [" one", "-two", "+2", " three"]);
        assert_eq!(lines(d, &c, "new/x.go"), ["+n", "+m"]);
        assert_eq!(lines(d, &c, "gone.go"), ["-x"]);
        assert!(lines(d, &c, "новое \"имя\".go").is_empty());
        assert!(file_diff(d, &c.from, None, "pic.png", None).unwrap().binary);
        assert!(file_diff(d, &c.from, None, "raw.bin", None).unwrap().binary);
    }

    #[test]
    fn a_renamed_file_shows_only_its_changed_lines() {
        let t = fixture();
        let d = t.path();
        run(d, &["mv", "old name.go", "b.go"]);
        write(d, "b.go", "1\n2\n3\n4\nfive\n6\n7\n8\n");
        commit(d, "rename");
        let c = whole(d);
        let got = lines(d, &c, "b.go");
        assert_eq!(got.len(), 9);
        assert!(got.contains(&"-5".to_string()) && got.contains(&"+five".to_string()));
    }

    #[test]
    fn scopes() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "one\n2\nthree\n");
        let first = commit(d, "first");
        write(d, "b.go", "b\n");
        commit(d, "second");
        write(d, "c.go", "c\n");

        assert_eq!(paths(&whole(d)), ["a.go", "b.go", "c.go"]);
        let c = changes(d, &Scope::Uncommitted, None).unwrap();
        assert_eq!(paths(&c), ["c.go"]);
        let c = changes(d, &Scope::Commit { sha: first }, None).unwrap();
        assert_eq!(paths(&c), ["a.go"]);
        assert_eq!(lines(d, &c, "a.go"), [" one", "-two", "+2", " three"]);
        // The first commit has no parent.
        let root = run(d, &["rev-list", "--max-parents=0", "HEAD"]);
        let c = changes(d, &Scope::Commit { sha: root }, None).unwrap();
        assert_eq!(c.files.len(), 3);
        for sha in ["--output=x", "HEAD", &"0".repeat(40)] {
            let sha = sha.to_string();
            assert!(changes(d, &Scope::Commit { sha }, None).is_err());
        }
    }

    #[test]
    fn base_comes_from_the_reflog_and_can_be_chosen() {
        let t = fixture();
        let d = t.path();
        run(d, &["checkout", "-q", "-b", "test", "master"]);
        write(d, "t.go", "t\n");
        commit(d, "on test");
        run(d, &["checkout", "-q", "-b", "K-2", "refs/heads/test"]);
        run(d, &["branch", "-m", "feature/K-2"]);
        assert_eq!(whole(d).base.as_deref(), Some("test"));
        assert!(whole(d).files.is_empty());

        let c = changes(d, &Scope::Branch, Some("master")).unwrap();
        assert_eq!(c.base.as_deref(), Some("master"));
        assert_eq!(paths(&c), ["t.go"]);
        // Gone, or the branch itself: found again.
        for bad in ["nope", "feature/K-2"] {
            let c = changes(d, &Scope::Branch, Some(bad)).unwrap();
            assert_eq!(c.base.as_deref(), Some("test"));
        }
    }

    #[test]
    fn a_branch_checked_out_from_origin_is_not_its_own_base() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "changed\n");
        let sha = commit(d, "pushed");
        run(d, &["update-ref", "refs/remotes/origin/K-9", &sha]);
        run(
            d,
            &["checkout", "-q", "-b", "K-9", "refs/remotes/origin/K-9"],
        );
        let c = whole(d);
        assert_eq!(c.base.as_deref(), Some("master"));
        assert_eq!(paths(&c), ["a.go"]);
    }

    #[test]
    fn a_merged_fresh_origin_brings_no_foreign_changes() {
        let t = fixture();
        let d = t.path();
        write(d, "mine.go", "m\n");
        commit(d, "mine");
        // origin/master went on; the local master did not.
        run(d, &["checkout", "-q", "--detach", "master"]);
        write(d, "foreign.go", "f\n");
        let foreign = commit(d, "foreign");
        run(d, &["update-ref", "refs/remotes/origin/master", &foreign]);
        run(d, &["checkout", "-q", "K-1"]);
        run(d, &["merge", "-q", "--no-edit", &foreign]);
        let c = whole(d);
        assert_eq!(paths(&c), ["mine.go"]);
        let subjects: Vec<_> = c.commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["mine"]);
    }

    #[test]
    fn no_base_still_shows_uncommitted_changes_and_the_choice() {
        let t = fixture();
        let d = t.path();
        run(d, &["checkout", "-q", "--orphan", "lone"]);
        run(d, &["rm", "-rqf", "--cached", "."]);
        commit(d, "unrelated");
        run(d, &["branch", "-m", "master", "trunk"]);
        write(d, "a.go", "dirty\n");
        let c = whole(d);
        assert_eq!((c.base.as_deref(), c.forked), (None, false));
        assert_eq!(c.bases, ["K-1", "trunk"]);
        assert_eq!(paths(&c), ["a.go"]);
    }

    #[test]
    fn a_conflict_is_listed_once() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "ours\n");
        commit(d, "ours");
        run(d, &["checkout", "-q", "master"]);
        write(d, "a.go", "theirs\n");
        commit(d, "theirs");
        run(d, &["checkout", "-q", "K-1"]);
        try_merge(d, "merge", "master");
        let c = changes(d, &Scope::Uncommitted, None).unwrap();
        assert_eq!(paths(&c), ["a.go"]);
        assert_eq!(c.files[0].status, FileStatus::Conflict);
        assert!(
            lines(d, &c, "a.go")
                .iter()
                .any(|l| l.starts_with("+<<<<<<<"))
        );
    }

    fn try_merge(d: &Path, verb: &str, other: &str) {
        let out = Command::new("git")
            .arg("-C")
            .arg(d)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args([verb, other])
            .output()
            .unwrap();
        assert!(!out.status.success());
    }

    #[test]
    fn a_conflict_with_a_deletion_is_listed() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "ours\n");
        run(d, &["rm", "-q", "gone.go"]);
        commit(d, "ours");
        run(d, &["checkout", "-q", "master"]);
        run(d, &["rm", "-q", "a.go"]);
        write(d, "gone.go", "theirs\n");
        commit(d, "theirs");
        run(d, &["checkout", "-q", "K-1"]);
        try_merge(d, "merge", "master");
        let c = changes(d, &Scope::Uncommitted, None).unwrap();
        assert_eq!(paths(&c), ["a.go", "gone.go"]);
        assert!(c.files.iter().all(|f| f.status == FileStatus::Conflict));
        assert_eq!(c.files[0].added, Some(0));
        assert_eq!(lines(d, &c, "gone.go"), ["+theirs"]);
    }

    #[test]
    fn a_stopped_merge_brings_no_foreign_changes() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "ours\n");
        commit(d, "ours");
        run(d, &["checkout", "-q", "master"]);
        write(d, "a.go", "theirs\n");
        write(d, "foreign.go", "f\n");
        commit(d, "theirs");
        run(d, &["checkout", "-q", "K-1"]);
        try_merge(d, "merge", "master");
        let c = whole(d);
        assert_eq!(paths(&c), ["a.go"]);
        assert_eq!(c.files[0].status, FileStatus::Conflict);
        assert_eq!(c.commits.len(), 1);
    }

    #[test]
    fn a_stopped_rebase_keeps_the_branch_and_its_base() {
        let t = fixture();
        let d = t.path();
        run(d, &["checkout", "-q", "-b", "test", "master"]);
        write(d, "t.go", "t\n");
        commit(d, "on test");
        run(d, &["checkout", "-q", "-b", "K-2", "refs/heads/test"]);
        write(d, "a.go", "mine\n");
        commit(d, "mine");
        run(d, &["checkout", "-q", "test"]);
        write(d, "a.go", "foreign\n");
        commit(d, "more on test");
        run(d, &["checkout", "-q", "K-2"]);
        try_merge(d, "rebase", "test");
        let c = whole(d);
        assert_eq!(
            (c.branch.as_str(), c.base.as_deref()),
            ("K-2", Some("test"))
        );
        assert!(!c.bases.contains(&"K-2".to_string()));
        assert_eq!(paths(&c), ["a.go"]);
        assert!(c.commits.is_empty());
    }

    #[test]
    fn a_file_that_became_a_folder_shows_only_its_own_lines() {
        let t = fixture();
        let d = t.path();
        run(d, &["rm", "-q", "a.go", "gone.go"]);
        write(d, "a.go/x.go", "x1\n");
        write(d, "a.go/y.go", "y1\n");
        // And a file that moved into a folder of its own name.
        run(d, &["mv", "old name.go", "tmp"]);
        write(d, "old name.go/other.go", "other\n");
        run(d, &["mv", "tmp", "old name.go/main.go"]);
        write(d, "old name.go/main.go", "1\n2\n3\n4\n5\n6\n7\neight\n");
        commit(d, "folders");
        let c = whole(d);
        assert_eq!(lines(d, &c, "a.go"), ["-one", "-two", "-three"]);
        assert_eq!(lines(d, &c, "a.go/x.go"), ["+x1"]);
        let f = file(&c, "old name.go/main.go");
        assert_eq!(f.status, FileStatus::Renamed);
        let got = lines(d, &c, "old name.go/main.go");
        assert_eq!(got.len(), 9);
        assert!(got.contains(&"+eight".to_string()));
    }

    #[test]
    fn a_submodule_shows_its_commits() {
        let t = fixture();
        let d = t.path();
        let link = |sha: &str| {
            let entry = format!("160000,{sha},lib");
            run(d, &["update-index", "--add", "--cacheinfo", &entry]);
            run(d, &["commit", "-qm", "lib"]);
            run(d, &["rev-parse", "HEAD"])
        };
        link(&"1".repeat(40));
        let sha = link(&"2".repeat(40));
        let c = changes(d, &Scope::Commit { sha }, None).unwrap();
        assert_eq!(paths(&c), ["lib"]);
        assert_eq!(lines(d, &c, "lib").len(), 2);
    }

    #[test]
    fn a_folder_with_a_pattern_in_its_name_is_left_out_too() {
        let t = fixture();
        let d = t.path();
        write(d, "[x]*", "was a file\n");
        run(d, &["checkout", "-q", "master"]);
        commit(d, "file");
        run(d, &["checkout", "-q", "K-1"]);
        run(d, &["reset", "-q", "--hard", "master"]);
        run(d, &["rm", "-q", "[x]*"]);
        write(d, "[x]*/in.go", "in\n");
        let sha = commit(d, "folder");
        let c = changes(d, &Scope::Commit { sha }, None).unwrap();
        assert_eq!(lines(d, &c, "[x]*"), ["-was a file"]);
    }

    #[test]
    fn files_of_revmux_are_not_listed() {
        let t = fixture();
        let d = t.path();
        write(d, ".revmux/profile.md", "p\n");
        write(d, "docs/.revmux.md", "d\n");
        let sha = commit(d, "both");
        write(d, ".revmux/tasks/a.md", "a\n");
        let hidden = |c: &Changes| paths(c).iter().any(|p| p.starts_with(".revmux/"));
        assert!(!hidden(&whole(d)));
        assert!(paths(&whole(d)).contains(&"docs/.revmux.md"));
        for scope in [Scope::Uncommitted, Scope::Commit { sha }] {
            assert!(!hidden(&changes(d, &scope, None).unwrap()));
        }

        run(d, &["mv", "docs/.revmux.md", ".revmux/moved.md"]);
        let c = changes(d, &Scope::Uncommitted, None).unwrap();
        assert!(!hidden(&c));
        assert_eq!(file(&c, "docs/.revmux.md").status, FileStatus::Deleted);
    }

    #[test]
    fn own_files_come_before_vendor_when_there_are_too_many() {
        let t = fixture();
        let d = t.path();
        for i in 0..FILES_MAX {
            write(d, &format!("vendor/{i}.go"), "v\n");
        }
        write(d, "web/own.go", "o\n");
        commit(d, "many");
        for i in 0..FILES_MAX * 3 / 4 {
            write(d, &format!("zz/{i}.go"), "n\n");
        }
        let c = whole(d);
        assert!(c.cut);
        assert_eq!(c.files.len(), FILES_MAX);
        assert!(paths(&c).contains(&"web/own.go"));
        let new = c.files.iter().filter(|f| f.path.starts_with("zz/"));
        assert_eq!(new.count(), FILES_MAX * 3 / 4);
    }

    #[test]
    fn only_listed_untracked_files_are_read() {
        let t = fixture();
        let d = t.path();
        write(d, ".gitignore", "secret\n");
        write(d, "secret", "s\n");
        std::os::unix::fs::symlink("/etc/hosts", d.join("link")).unwrap();
        let out = TempDir::new().unwrap();
        write(out.path(), "x", "outside\n");
        let c = whole(d);
        assert_eq!(paths(&c), [".gitignore", "link"]);
        // The link itself, not what it leads to.
        assert_eq!(lines(d, &c, "link"), ["+/etc/hosts"]);
        let outside = out.path().join("x");
        for p in ["secret", "../x", outside.to_str().unwrap()] {
            let r = file_diff(d, &c.from, None, p, None);
            assert!(r.is_err() || r.unwrap().diff.hunks.is_empty(), "{p}");
        }
        assert!(file_diff(d, "--output=x", None, "a.go", None).is_err());
    }

    #[test]
    fn names_are_not_patterns() {
        let t = fixture();
        let d = t.path();
        write(d, "*.go", "star\n");
        write(d, "a.go", "changed\n");
        commit(d, "work");
        assert_eq!(lines(d, &whole(d), "*.go"), ["+star"]);
    }

    #[test]
    fn the_index_is_not_written_and_no_diff_program_or_fsmonitor_runs() {
        let t = fixture();
        let d = t.path();
        let ran = d.join(".git/ran");
        let program = format!("touch '{}'; false", ran.display());
        run(d, &["config", "diff.external", &program]);
        run(d, &["config", "core.fsmonitor", &program]);
        run(d, &["config", "diff.autoRefreshIndex", "true"]);
        // Same content, another time: what a refresh would write down.
        let index = || fs::read(d.join(".git/index")).unwrap();
        let before = index();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        let f = fs::File::options()
            .write(true)
            .open(d.join("a.go"))
            .unwrap();
        f.set_modified(later).unwrap();
        let c = whole(d);
        assert!(c.files.is_empty());
        file_diff(d, &c.from, None, "a.go", None).unwrap();
        assert!(before == index());
        assert!(!ran.exists());
    }

    #[test]
    fn a_binary_file_that_was_only_touched_is_not_listed() {
        let t = fixture();
        let d = t.path();
        // The last one is `й` of two characters: git may look for it as one.
        let names = ["same.png", "*.png", "a\"b.png", "\u{438}\u{306}.png"];
        for name in names {
            write(d, name, "a\0b");
        }
        // As files that came from another system are kept.
        run(d, &["config", "core.precomposeunicode", "false"]);
        commit(d, "images");
        run(d, &["config", "core.precomposeunicode", "true"]);
        run(d, &["config", "diff.noprefix", "true"]);
        let touch = |name: &str| {
            let f = fs::File::options().write(true).open(d.join(name)).unwrap();
            f.set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
                .unwrap();
        };
        let modified = || {
            let c = changes(d, &Scope::Uncommitted, None).unwrap();
            let modified = |f: &&ChangedFile| f.status == FileStatus::Modified;
            c.files.iter().filter(modified).count()
        };
        names.iter().for_each(|n| touch(n));
        assert_eq!(modified(), 0);
        for (n, name) in names.iter().enumerate() {
            write(d, name, "a\0c");
            assert_eq!(modified(), n + 1, "{name}");
        }
        commit(d, "changed");
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(d.join("same.png"), mode).unwrap();
        assert_eq!(modified(), 1);
    }

    #[test]
    fn a_binary_file_git_converts_is_listed() {
        let t = fixture();
        let d = t.path();
        write(d, "a.png", "a\r\n\0b");
        commit(d, "image");
        run(d, &["config", "filter.f.clean", "printf 'p\\0q'"]);
        let listed = |attributes: &str| {
            write(d, ".gitattributes", &format!("*.png {attributes}\n"));
            let f = fs::File::options().write(true).open(d.join("a.png"));
            let later = std::time::SystemTime::now() + Duration::from_secs(60);
            f.unwrap().set_modified(later).unwrap();
            paths(&changes(d, &Scope::Uncommitted, None).unwrap()).contains(&"a.png")
        };
        // The same bytes on disk, but git would keep others.
        for converts in ["filter=f", "text", "text eol=lf", "eol=crlf", "ident"] {
            assert!(listed(converts), "{converts}");
        }
        assert!(listed("working-tree-encoding=UTF-16LE"));
        for leaves in ["diff", "binary", "text=auto"] {
            assert!(!listed(leaves), "{leaves}");
        }
    }

    #[test]
    fn a_file_is_compared_with_an_object_of_either_kind() {
        for format in ["sha1", "sha256"] {
            let t = TempDir::new().unwrap();
            let d = t.path();
            run(d, &["init", "-q", "--object-format", format]);
            write(d, "a.png", "a\0b");
            let id = run(d, &["hash-object", "a.png"]);
            assert!(is_blob(&d.join("a.png"), &id), "{format}");
            write(d, "a.png", "a\0c");
            assert!(!is_blob(&d.join("a.png"), &id));
            assert!(!is_blob(&d.join("gone.png"), &id));
        }
    }

    #[test]
    fn stamp_follows_the_file() {
        let t = fixture();
        let d = t.path();
        write(d, "a.go", "x\n");
        let first = file(&whole(d), "a.go").stamp.clone();
        assert_eq!(first, file(&whole(d), "a.go").stamp);
        write(d, "a.go", "xyz\n");
        assert_ne!(first, file(&whole(d), "a.go").stamp);
    }

    #[test]
    fn a_file_written_again_keeps_its_hash() {
        let t = fixture();
        let d = t.path();
        let first = file_id(d, "a.go").unwrap();
        assert_eq!(first.stamp, stamp(&d.join("a.go")));
        let f = fs::File::options()
            .write(true)
            .open(d.join("a.go"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
            .unwrap();
        let again = file_id(d, "a.go").unwrap();
        assert_ne!(again.stamp, first.stamp);
        assert_eq!(again.hash, first.hash);
        write(d, "a.go", "other\n");
        assert_ne!(file_id(d, "a.go").unwrap().hash, first.hash);
        fs::remove_file(d.join("a.go")).unwrap();
        assert_eq!(file_id(d, "a.go").unwrap(), FileId::default());
        assert_eq!(file_id(d, "no/such.go").unwrap(), FileId::default());
    }

    #[test]
    fn a_submodule_is_known_by_its_commit() {
        let t = fixture();
        let d = t.path();
        fs::create_dir(d.join("sub")).unwrap();
        run(&d.join("sub"), &["init", "-q"]);
        write(d, "sub/a", "1");
        commit(&d.join("sub"), "one");
        let first = file_id(d, "sub").unwrap();
        assert_eq!(first.stamp, stamp(&d.join("sub")));
        write(d, "sub/a", "2");
        commit(&d.join("sub"), "two");
        let second = file_id(d, "sub").unwrap();
        assert_ne!(first.stamp, second.stamp);
        assert_ne!(first.hash, second.hash);
    }

    #[test]
    fn a_submodule_without_files_is_known_by_the_index() {
        let t = fixture();
        let d = t.path();
        fs::create_dir(d.join("sub")).unwrap();
        let point = |to: &str| {
            let entry = format!("160000,{},sub", to.repeat(40));
            run(d, &["update-index", "--add", "--cacheinfo", &entry]);
            file_id(d, "sub").unwrap()
        };
        let first = point("a");
        run(d, &["commit", "-qm", "other"]);
        assert_eq!(first, file_id(d, "sub").unwrap());
        assert_ne!(first, point("b"));
    }

    #[test]
    fn a_file_outside_the_worktree_is_not_read() {
        let t = fixture();
        let d = t.path();
        let other = TempDir::new().unwrap();
        write(other.path(), "secret", "x");
        std::os::unix::fs::symlink(other.path(), d.join("link")).unwrap();
        let absolute = other.path().join("secret");
        for path in ["", "../a.go", "link/secret", absolute.to_str().unwrap()] {
            assert!(file_id(d, path).is_err(), "{path}");
        }
        // The link itself is a file of the worktree.
        assert!(!file_id(d, "link").unwrap().hash.is_empty());
    }

    #[test]
    fn lines_that_look_like_headers_stay_lines() {
        let p = parse_patch(
            "diff --git a/q b/q\n--- a/q\n+++ b/q\n@@ -1,2 +1,2 @@ fn x\n--- old\n+@@ -1 +1 @@\n \n\\ No newline at end of file\n@@ -9 +9,0 @@\n-z\n",
        );
        assert_eq!(p.diff.hunks.len(), 2);
        assert_eq!(
            p.diff.hunks[0].lines,
            [
                "--- old",
                "+@@ -1 +1 @@",
                " ",
                "\\ No newline at end of file"
            ]
        );
        assert_eq!(p.diff.hunks[1].old_start, Some(9));
    }

    #[test]
    fn a_very_large_file_comes_without_its_unchanged_parts() {
        let t = fixture();
        let d = t.path();
        let big: String = (0..150_000).map(|i| format!("line {i}\n")).collect();
        write(d, "big.txt", &big);
        commit(d, "big");
        write(d, "big.txt", &big.replace("line 700\n", "changed\n"));
        let c = changes(d, &Scope::Uncommitted, None).unwrap();
        assert_eq!(lines(d, &c, "big.txt").len(), 8);
    }
}
