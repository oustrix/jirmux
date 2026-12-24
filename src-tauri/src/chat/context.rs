//! What a chat knows from the start: the task, its analysis, its repositories
//! and where shared memory lives. Pure functions over paths; no git is run.

use crate::analysis::store::RepoMeta;
use crate::sessions::encode_project_name;
use crate::worktree::{TaskRepo, canon};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const WHY_MAX_CHARS: usize = 200;

/// What a chat is started with.
#[derive(Clone, Debug, Default)]
pub struct ChatContext {
    /// See `context_note`.
    pub note: String,
    /// See `memory_settings`.
    pub settings: Option<Value>,
}

impl ChatContext {
    /// Arguments of `claude`, which may do what `rules` say without asking.
    pub fn args(&self, rules: &[String]) -> Vec<String> {
        // Without the snapshot flag a resumed chat keeps the note it was
        // started with.
        let mut args = vec!["--system-prompt-snapshot", "off"];
        args.extend(["--append-system-prompt", &self.note]);
        // All in one: of two `--settings` only one would count.
        let mut settings = self.settings.clone();
        if !rules.is_empty() {
            settings.get_or_insert_with(|| json!({}))["permissions"] = json!({ "allow": rules });
        }
        let settings = settings.map(|s| s.to_string());
        if let Some(settings) = &settings {
            args.extend(["--settings", settings]);
        }
        args.into_iter().map(String::from).collect()
    }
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
    pub work: Work,
}

/// Whose chat it is, and which worktrees it may change.
#[derive(Debug)]
pub enum Work {
    /// The user's own: all of the task.
    All,
    /// An agent that only reads.
    Nothing,
    /// An agent: those its pipeline was given.
    In(Vec<PathBuf>),
    /// An agent with no run that tells which: closed, made anew, broken, or not
    /// loaded yet.
    Unknown,
}

/// `s` on one line, at most `max` characters.
pub(crate) fn one_line(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

/// What a chat may do in the worktrees of one repository.
fn place_of(trees: &[&Path], work: &Work) -> String {
    let list = |trees: Vec<&Path>| {
        let paths: Vec<_> = trees.iter().map(|t| t.display().to_string()).collect();
        paths.join(", ")
    };
    match work {
        Work::All => format!("work in {}", list(trees.to_vec())),
        Work::Nothing => format!("read only at {}", list(trees.to_vec())),
        Work::Unknown => format!("worktree at {}", list(trees.to_vec())),
        Work::In(own) => {
            let own: Vec<PathBuf> = own.iter().map(|p| canon(p)).collect();
            let (mine, others): (Vec<&Path>, Vec<&Path>) =
                trees.iter().partition(|t| own.contains(&canon(t)));
            let mut parts = Vec::new();
            if !mine.is_empty() {
                parts.push(format!("work in {}", list(mine)));
            }
            if !others.is_empty() {
                parts.push(format!("read only, not yours: {}", list(others)));
            }
            parts.join("; ")
        }
    }
}

/// The text for `--append-system-prompt`.
pub fn context_note(c: &ContextInput) -> String {
    let task = c.task_dir.display();
    // An agent does not look for more by itself: jirmux tells it.
    let more = match c.work {
        Work::All => "; more may be added while you talk, so list it again when you need one",
        _ => "",
    };
    let mut out = format!(
        "You are working on Jira task {}: {}\n\
         The task's folder is {task}. It holds the git worktrees of the task's repositories{more}. \
         Do not create worktrees for the task yourself. \
         Do not push: the user does it in the Pull requests tab of jirmux.\n",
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
        let trees = c.repos.iter().filter(|r| r.repo == *repo);
        let trees: Vec<&Path> = trees.map(|r| r.path.as_path()).collect();
        let place = if !trees.is_empty() {
            place_of(&trees, &c.work)
        } else if matches!(c.work, Work::All) {
            missing = true;
            format!("not added yet, read only at {}", repo.display())
        } else {
            format!("read only at {}", repo.display())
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
    out.push_str(match c.work {
        Work::All => "",
        Work::Nothing => "You only read: change nothing.\n",
        Work::In(_) => {
            "Change files only where it says \"work in\", and in a worktree jirmux tells you \
             later that it was added. All else is read only.\n"
        }
        Work::Unknown => {
            "jirmux cannot tell now which worktrees your pipeline gave you: change files only in \
             those you changed before, or where the user tells you to.\n"
        }
    });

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

/// The `--settings` that make a chat in the task's folder use the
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
) -> Option<Value> {
    let user: Value = serde_json::from_str(user_settings).unwrap_or_default();
    if cwd != task_dir || user.get("autoMemoryDirectory").is_some() {
        return None;
    }
    let dir = memory_dir(projects_dir, repo_root?);
    Some(json!({ "autoMemoryDirectory": dir }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::task_repos;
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
            self.note_for(Work::All, cwd, suggested)
        }

        fn note_for(&self, work: Work, cwd: &Path, suggested: &[RepoMeta]) -> String {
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
                work,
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
    fn an_agent_works_only_in_the_worktrees_of_its_pipeline() {
        let f = fx(&["api", "web", "docs"]);
        for (repo, dir) in [("api", "api"), ("api", "api-old"), ("web", "web")] {
            f.worktree(repo, dir);
        }
        let own = || Work::In(vec![f.task.join("api")]);
        let picked = [meta("api", "x"), meta("docs", "y")];
        let note = |work| f.note_for(work, &f.task, &picked);
        let line = |n: &str, repo: &str| {
            let mut lines = n.lines();
            let start = format!("- {repo}");
            lines.find(|l| l.starts_with(&start)).unwrap().to_string()
        };
        let at = |dir: &str| f.task.join(dir).display().to_string();

        let n = note(own());
        let expected = format!(
            "- api (x): work in {}; read only, not yours: {}",
            at("api"),
            at("api-old")
        );
        assert_eq!(line(&n, "api"), expected);
        assert_eq!(
            line(&n, "web"),
            format!("- web: read only, not yours: {}", at("web"))
        );
        assert!(
            line(&n, "docs").ends_with(&format!("read only at {}", f.root.join("docs").display()))
        );

        let n = note(Work::Nothing);
        assert!(line(&n, "api").contains("read only at"), "{n}");
        for work in [own(), Work::Nothing, Work::Unknown] {
            let n = note(work);
            // Its way is the block of its step.
            for own in ["ask the user to add", "list of chats", "more may be added"] {
                assert!(!n.contains(own), "{own}: {n}");
            }
            assert!(n.contains("Do not push") && n.contains("Read the analysis."));
        }
        for work in [Work::Nothing, Work::Unknown] {
            assert!(!note(work).contains(": work in"));
        }
    }

    #[test]
    fn the_note_of_the_users_chat() {
        let f = fx(&["api", "web"]);
        f.worktree("web", "web");
        let n = f.note(&f.task, &[meta("api", "x")]);
        let expected = format!(
            "You are working on Jira task K-1: Fix quota\n\
             The task's folder is {task}. It holds the git worktrees of the task's repositories; \
             more may be added while you talk, so list it again when you need one. \
             Do not create worktrees for the task yourself. \
             Do not push: the user does it in the Pull requests tab of jirmux.\n\n\
             Read the analysis.\n\n\
             Repositories of the task:\n\
             - api (x): not added yet, read only at {root}/api\n\
             - web: work in {task}/web\n\
             Never edit a repository that is not added: ask the user to add it under the list \
             of chats in jirmux.\n\n\
             Before you first work in a repository, read its CLAUDE.md and AGENTS.md if they \
             exist.\n",
            task = f.task.display(),
            root = f.root.display(),
        );
        assert_eq!(n, expected);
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
        let json = get(&f.task, Some(&f.root), "{}").unwrap();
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
