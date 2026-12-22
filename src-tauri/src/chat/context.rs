//! What a chat knows from the start: the task, its analysis, its repositories
//! and where shared memory lives. Pure functions over paths; no git is run.

use crate::analysis::store::RepoMeta;
use crate::sessions::encode_project_name;
use serde::Serialize;
use std::path::{Path, PathBuf};
use ts_rs::TS;

const WHY_MAX_CHARS: usize = 200;

/// What a chat is started with, in jirmux and in Rex alike.
#[derive(Clone, Debug, Default)]
pub struct ChatContext {
    /// See `context_note`.
    pub note: String,
    /// See `memory_settings`.
    pub settings: Option<String>,
}

impl ChatContext {
    /// Arguments of `claude`.
    pub fn args(&self) -> Vec<String> {
        // Without the snapshot flag a resumed chat keeps the note it was
        // started with.
        let mut args = vec!["--system-prompt-snapshot", "off"];
        args.extend(["--append-system-prompt", &self.note]);
        if let Some(settings) = &self.settings {
            args.extend(["--settings", settings]);
        }
        args.into_iter().map(String::from).collect()
    }
}

/// A worktree in the task's folder. `dir` may differ from the repository's
/// name, and one repository may have several.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct TaskRepo {
    pub dir: String,
    pub path: PathBuf,
    /// The repository it was made from.
    pub repo: PathBuf,
}

/// `<repo>` of a worktree's `.git` file (`gitdir: <repo>/.git/worktrees/<id>`).
fn parent_repo(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let gitdir = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
    let git = gitdir.parent()?.parent()?;
    (git.file_name()? == ".git").then(|| git.parent().map(Path::to_path_buf))?
}

/// The worktrees in `task_dir`, by folder name.
pub fn task_repos(task_dir: &Path) -> Vec<TaskRepo> {
    let mut out: Vec<TaskRepo> = std::fs::read_dir(task_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            Some(TaskRepo {
                dir: e.file_name().to_string_lossy().into_owned(),
                repo: parent_repo(&e.path())?,
                path: e.path(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Claude Code's auto memory folder of a project.
fn memory_dir(projects_dir: &Path, project: &Path) -> PathBuf {
    projects_dir
        .join(encode_project_name(project))
        .join("memory")
}

pub struct ContextInput<'a> {
    pub key: &'a str,
    pub summary: &'a str,
    /// `<worktrees root>/<KEY>`
    pub task_dir: &'a Path,
    /// Where the chat runs: `task_dir`, or a repository in it for a chat
    /// started before chats belonged to the task.
    pub cwd: &'a Path,
    pub repo_root: Option<&'a Path>,
    pub analysis_note: Option<String>,
    /// Repositories the analysis picked.
    pub suggested: &'a [RepoMeta],
    pub repos: &'a [TaskRepo],
    pub projects_dir: &'a Path,
}

/// `s` on one line, at most `max` characters.
pub(super) fn one_line(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

/// The text for `--append-system-prompt`.
pub fn context_note(c: &ContextInput) -> String {
    let task = c.task_dir.display();
    let mut out = format!(
        "You are working on Jira task {}: {}\n\
         The task's folder is {task}. It holds the git worktrees of the task's repositories; \
         more may be added while you talk, so list it again when you need one. \
         Do not create worktrees for the task yourself.\n",
        c.key,
        one_line(c.summary, WHY_MAX_CHARS),
    );
    if c.cwd != c.task_dir {
        out.push_str(
            "This chat was started inside one repository, but you may work in all of the task's.\n",
        );
    }
    if let Some(note) = &c.analysis_note {
        out.push_str(&format!("\n{note}\n"));
    }

    // (name, repository, why): what the analysis picked, then what was added besides.
    let mut listed: Vec<(String, PathBuf, Option<String>)> = Vec::new();
    if let Some(root) = c.repo_root {
        for m in c.suggested {
            // Written by a model that read Jira: kept to a line.
            let why = m.why.as_deref().map(|w| one_line(w, WHY_MAX_CHARS));
            let why = why.filter(|w| !w.is_empty());
            listed.push((m.name.clone(), root.join(&m.name), why));
        }
    }
    for r in c.repos {
        if !listed.iter().any(|(_, repo, _)| *repo == r.repo) {
            let name = r.repo.file_name().unwrap_or_default().to_string_lossy();
            listed.push((name.into_owned(), r.repo.clone(), None));
        }
    }
    let mut missing = false;
    if !listed.is_empty() {
        out.push_str("\nRepositories of the task:\n");
    }
    for (name, repo, why) in &listed {
        let worktrees: Vec<String> = c
            .repos
            .iter()
            .filter(|r| r.repo == *repo)
            .map(|r| r.path.display().to_string())
            .collect();
        let place = if worktrees.is_empty() {
            missing = true;
            format!("not added yet, read only at {}", repo.display())
        } else {
            format!("work in {}", worktrees.join(", "))
        };
        let why = why.as_ref().map(|w| format!(" ({w})")).unwrap_or_default();
        out.push_str(&format!("- {name}{why}: {place}\n"));
    }
    if missing {
        out.push_str(
            "Never edit a repository that is not added: ask the user to add it \
             under the list of chats in jirmux.\n",
        );
    }

    out.push_str(
        "\nBefore you first work in a repository, read its CLAUDE.md and AGENTS.md if they exist.\n",
    );
    if let Some(file) = c
        .repo_root
        .map(|r| r.join("CLAUDE.md"))
        .filter(|f| f.is_file())
    {
        out.push_str(&format!(
            "Read {} too: it applies to all of them.\n",
            file.display()
        ));
    }
    for (name, repo, _) in &listed {
        let file = memory_dir(c.projects_dir, repo).join("MEMORY.md");
        if file.metadata().is_ok_and(|m| m.len() > 0) {
            out.push_str(&format!(
                "Notes from earlier work in {name}: {}. Read them before working there.\n",
                file.display()
            ));
        }
    }
    out
}

/// The JSON for `--settings` that makes a chat in the task's folder use the
/// repository root's memory: by default each task would get an empty one.
/// `None` for a chat inside a repository (it has that repository's memory)
/// and when the user chose a folder in `user_settings`
/// (`~/.claude/settings.json`).
pub fn memory_settings(
    cwd: &Path,
    task_dir: &Path,
    repo_root: Option<&Path>,
    projects_dir: &Path,
    user_settings: &str,
) -> Option<String> {
    let user: serde_json::Value = serde_json::from_str(user_settings).unwrap_or_default();
    if cwd != task_dir || user.get("autoMemoryDirectory").is_some() {
        return None;
    }
    let dir = memory_dir(projects_dir, repo_root?);
    Some(serde_json::json!({ "autoMemoryDirectory": dir }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fx {
        _dir: tempfile::TempDir,
        root: PathBuf,
        task: PathBuf,
        projects: PathBuf,
    }

    /// A repository root with `names`, a task folder and a projects folder.
    fn fx(names: &[&str]) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repos");
        for n in names {
            fs::create_dir_all(root.join(n).join(".git/worktrees")).unwrap();
        }
        let task = dir.path().join("wt/K-1");
        fs::create_dir_all(&task).unwrap();
        let projects = dir.path().join("projects");
        Fx {
            root,
            task,
            projects,
            _dir: dir,
        }
    }

    impl Fx {
        fn worktree(&self, repo: &str, dir: &str) {
            let p = self.task.join(dir);
            fs::create_dir_all(&p).unwrap();
            let git = self.root.join(repo).join(".git/worktrees").join(dir);
            fs::write(p.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        }

        fn memory(&self, repo: &str) -> PathBuf {
            let dir = memory_dir(&self.projects, &self.root.join(repo));
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("MEMORY.md");
            fs::write(&file, "- fact").unwrap();
            file
        }

        fn note(&self, cwd: &Path, suggested: &[RepoMeta]) -> String {
            context_note(&ContextInput {
                key: "K-1",
                summary: "Fix quota",
                task_dir: &self.task,
                cwd,
                repo_root: Some(&self.root),
                analysis_note: Some("Read the analysis.".into()),
                suggested,
                repos: &task_repos(&self.task),
                projects_dir: &self.projects,
            })
        }
    }

    fn meta(name: &str, why: &str) -> RepoMeta {
        RepoMeta {
            name: name.into(),
            why: Some(why.into()),
            ..Default::default()
        }
    }

    #[test]
    fn matches_worktrees_by_parent_repo() {
        let f = fx(&["etcd"]);
        f.worktree("etcd", "etcd-master");
        f.worktree("etcd", "etcd-test");
        fs::create_dir_all(f.task.join("notes")).unwrap();
        let r = task_repos(&f.task);
        let dirs: Vec<&str> = r.iter().map(|r| r.dir.as_str()).collect();
        assert_eq!(dirs, ["etcd-master", "etcd-test"]);
        assert!(r.iter().all(|r| r.repo == f.root.join("etcd")));
        assert!(task_repos(Path::new("/nope")).is_empty());
    }

    #[test]
    fn suggested_repo_without_worktree_is_read_only() {
        let f = fx(&["api"]);
        let n = f.note(&f.task, &[meta("api", "owns the check")]);
        let line = n.lines().find(|l| l.starts_with("- api")).unwrap();
        assert!(line.contains("owns the check"), "{n}");
        assert!(line.contains(&f.root.join("api").display().to_string()));
        assert!(line.contains("read only"), "{n}");
        assert!(n.contains("ask the user to add it"), "{n}");
        assert!(n.contains("Read the analysis."));
        assert!(n.contains("K-1") && n.contains("Fix quota"));
    }

    #[test]
    fn suggested_repo_with_two_worktrees_lists_both() {
        let f = fx(&["etcd", "api"]);
        f.worktree("etcd", "etcd-master");
        f.worktree("etcd", "etcd-test");
        f.worktree("api", "api");
        let n = f.note(&f.task, &[meta("etcd", "configs")]);
        let line = n.lines().find(|l| l.starts_with("- etcd")).unwrap();
        for d in ["etcd-master", "etcd-test"] {
            assert!(line.contains(&f.task.join(d).display().to_string()), "{n}");
        }
        assert!(!line.contains("read only"));
        // Added, though the analysis does not name it.
        let api = n.lines().find(|l| l.starts_with("- api")).unwrap();
        assert!(api.contains(&f.task.join("api").display().to_string()));
        assert_eq!(n.matches("- etcd").count(), 1, "{n}");
    }

    #[test]
    fn why_is_one_line_and_cut_at_200() {
        let f = fx(&["api"]);
        let n = f.note(
            &f.task,
            &[meta("api", &format!("a\n- b {}", "я".repeat(300)))],
        );
        let line = n.lines().find(|l| l.starts_with("- api")).unwrap();
        assert!(line.contains("a - b я"), "{n}");
        assert_eq!(line.matches('я').count(), 200 - "a - b ".len());
    }

    #[test]
    fn mentions_existing_memory_only() {
        let f = fx(&["api", "web"]);
        let mem = f.memory("api");
        let n = f.note(&f.task, &[meta("api", "x"), meta("web", "y")]);
        assert!(n.contains(&mem.display().to_string()), "{n}");
        assert_eq!(n.matches("MEMORY.md").count(), 1, "{n}");
    }

    #[test]
    fn root_instructions_only_when_they_exist() {
        let f = fx(&["api"]);
        let file = f.root.join("CLAUDE.md");
        let path = file.display().to_string();
        assert!(!f.note(&f.task, &[]).contains(&path));
        fs::write(&file, "x").unwrap();
        assert!(f.note(&f.task, &[]).contains(&path));
    }

    #[test]
    fn old_chat_is_told_where_it_started() {
        let f = fx(&["api"]);
        f.worktree("api", "api");
        let started = "This chat was started inside one repository";
        assert!(!f.note(&f.task, &[]).contains(started));
        assert!(f.note(&f.task.join("api"), &[]).contains(started));
    }

    #[test]
    fn memory_only_for_task_folder() {
        let f = fx(&["api"]);
        let get = |cwd: &Path, root: Option<&Path>, user: &str| {
            memory_settings(cwd, &f.task, root, &f.projects, user)
        };
        let json: serde_json::Value =
            serde_json::from_str(&get(&f.task, Some(&f.root), "{}").unwrap()).unwrap();
        assert_eq!(
            json["autoMemoryDirectory"],
            memory_dir(&f.projects, &f.root).to_string_lossy().as_ref()
        );
        assert_eq!(get(&f.task.join("api"), Some(&f.root), "{}"), None);
        assert_eq!(get(&f.task, None, "{}"), None);
        let own = r#"{"autoMemoryDirectory":"~/m"}"#;
        assert_eq!(get(&f.task, Some(&f.root), own), None);
        assert!(get(&f.task, Some(&f.root), "").is_some());
    }
}
