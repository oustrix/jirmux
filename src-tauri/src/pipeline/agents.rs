//! Agents: a prompt, a model and an access level each, one file per agent, and
//! the skills this machine has for them.

use std::fs::DirEntry;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::analysis::store::{private_dir, write_atomic};
use crate::chat::model::ModelChoice;

/// What an agent may do at most; ordered, so that a step may only lower it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Access {
    Read,
    /// Reads, and runs the agent's commands: tests, which run code.
    Commands,
    Edit,
}

impl Access {
    /// Only what a list allows, for the chat's whole life: no mode, no settings
    /// and no answer of the user widens it.
    pub fn is_fixed(self) -> bool {
        self < Access::Edit
    }

    /// It works in the worktrees: an approval has to have made them, and nobody
    /// else may work there at the same time.
    pub fn uses_places(self) -> bool {
        self > Access::Read
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpServer {
    CodebaseMemory,
    Jira,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Agent {
    /// The file's stem, `[a-z0-9-]+`.
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub model: ModelChoice,
    pub access: Access,
    pub skills: Vec<String>,
    /// How the commands that `Commands` allows begin. Each of them runs tests:
    /// one that succeeds counts as proof.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Not used with `Edit`: a chat then has all of the user's.
    pub mcp: Vec<McpServer>,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct AgentEntry {
    /// With an `error`, the built-in one, or only the id of the file.
    pub agent: Agent,
    pub builtin: bool,
    /// A built-in one has a file that says something else.
    pub changed: bool,
    pub error: Option<String>,
}

const BUILT_IN: [&str; 5] = [
    "architect",
    "implementer",
    "unit-qa",
    "manual-qa",
    "analyst",
];
const TEST_COMMANDS: [&str; 4] = ["go test", "make test", "mise run test", "npm test"];

fn built_in(id: &str) -> Option<Agent> {
    let agent = |name: &str, prompt: &str, access| Agent {
        id: id.to_string(),
        name: name.to_string(),
        prompt: prompt.to_string(),
        model: ModelChoice::default(),
        access,
        skills: Vec::new(),
        commands: Vec::new(),
        mcp: Vec::new(),
    };
    match id {
        "architect" => Some(Agent {
            model: ModelChoice {
                model: Some("opus".into()),
                effort: Some("high".into()),
            },
            mcp: vec![McpServer::CodebaseMemory, McpServer::Jira],
            ..agent(
                "Architect",
                "Read the analysis and the code it points to. Propose one solution, in half a page:\n\
                 what changes and where, why so, what it does not cover.\n\
                 Name the repositories to change. Ask only what blocks the work.",
                Access::Read,
            )
        }),
        "implementer" => Some(agent(
            "Implementer",
            "Implement the approved solution, with unit tests.\n\
             Commit by the rules of the repository.\n\
             Say plainly where you had to leave the solution, and why.",
            Access::Edit,
        )),
        "unit-qa" => Some(Agent {
            commands: TEST_COMMANDS.map(String::from).to_vec(),
            mcp: vec![McpServer::CodebaseMemory, McpServer::Jira],
            ..agent(
                "Unit QA",
                "You answer for the unit tests of a task whose code another agent writes.\n\
                 Think of what may break: the borders, the errors, the old behaviour that must stay.\n\
                 Name behaviour, not functions: the code may turn out otherwise than you expect.\n\
                 Few points that matter are better than many that do not.",
                Access::Commands,
            )
        }),
        "manual-qa" => Some(Agent {
            mcp: vec![McpServer::CodebaseMemory, McpServer::Jira],
            ..agent(
                "Manual QA",
                "You write the plan by which a person tries a task on the stand. Another agent \
                 writes the code.\n\
                 Think of what a user or a calling service sees: requests, answers, screens, \
                 stored data, messages, logs. What unit tests check already needs no point.\n\
                 Go through the ways the services work together, the old behaviour that must \
                 stay, and the errors.\n\
                 Say what the stand needs first: migrations, configuration, the order of the \
                 release.\n\
                 Do not invent addresses, accounts or data: name what you do not know.\n\
                 Few points that matter are better than many that do not.",
                Access::Read,
            )
        }),
        "analyst" => Some(Agent {
            model: ModelChoice {
                model: Some("opus".into()),
                effort: Some("high".into()),
            },
            mcp: vec![McpServer::CodebaseMemory, McpServer::Jira],
            ..agent(
                "Analyst",
                "You research a task that has to end in analytics, not in code, and talk it over \
                 with the user.\n\
                 The analysis is where you start, not where you stop. It looked at three \
                 repositories at most: go into any other that is connected.\n\
                 Look for:\n\
                 - who uses what the task is about, and what that uses in turn, across repositories;\n\
                 - the data it touches: tables, topics, protos, configuration, schedules;\n\
                 - linked and earlier issues, and the pages with the requirements.\n\
                 Name the evidence of every connection: a place in the code, an issue or a page.\n\
                 Say what you looked for and did not find, and what you could not check.\n\
                 Answer from the sources what can be answered there. Ask the user only about the rest.",
                Access::Read,
            )
        }),
        _ => None,
    }
}

/// An id names a file, so nothing else may be in it.
fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn check_id(id: &str) -> Result<(), String> {
    if is_id(id) {
        Ok(())
    } else {
        Err(format!(
            "`{id}` is not an agent id: only a-z, 0-9 and `-` may be used"
        ))
    }
}

/// It becomes a permission rule, where some characters have a meaning.
fn safe_command(command: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/:@=+-".contains(c);
    command
        .split(' ')
        .all(|word| !word.is_empty() && word.chars().all(plain))
        && !command.starts_with('-')
}

/// What both a saved and a hand-written agent must hold.
fn check(agent: &Agent) -> Result<(), String> {
    check_id(&agent.id)?;
    // A line break would let the front matter hold a `---` line.
    let one_line = |s: &str| !s.contains(char::is_control);
    if agent.name.trim().is_empty() || !one_line(&agent.name) {
        return Err("the name must be one line, not empty".into());
    }
    if !agent.skills.iter().all(|s| one_line(s)) {
        return Err("a skill's name must be one line".into());
    }
    if let Some(bad) = agent.commands.iter().find(|c| !safe_command(c)) {
        return Err(format!(
            "the command `{bad}` must be plain words, such as `go test`"
        ));
    }
    if !agent.model.is_valid() {
        return Err("the model and the effort must be single words, not flags".into());
    }
    if agent.prompt.trim().is_empty() {
        return Err("the prompt is empty".into());
    }
    Ok(())
}

/// The TOML between the `---` lines of an agent's file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    /// Not `Access`: a level to come gets an error of its own.
    access: String,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
    #[serde(default)]
    mcp: Vec<McpServer>,
}

fn write(agent: &Agent) -> Result<String, String> {
    let front = Front {
        name: agent.name.clone(),
        model: agent.model.model.clone(),
        effort: agent.model.effort.clone(),
        access: match agent.access {
            Access::Read => "read",
            Access::Commands => "commands",
            Access::Edit => "edit",
        }
        .to_string(),
        skills: agent.skills.clone(),
        commands: agent.commands.clone(),
        mcp: agent.mcp.clone(),
    };
    let front = toml::to_string(&front).map_err(|e| e.to_string())?;
    // The last line break is the file's, not the prompt's: `parse` drops it.
    Ok(format!("---\n{front}---\n{}\n", agent.prompt))
}

fn parse(id: &str, text: &str) -> Result<Agent, String> {
    // Editors of other systems add these.
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or("it does not start with a `---` line")?;
    let (front, prompt) = rest
        .split_once("\n---\n")
        .ok_or("the front matter is not closed by a `---` line")?;
    let front: Front = toml::from_str(front).map_err(|e| e.message().to_string())?;
    let access = match front.access.as_str() {
        "read" => Access::Read,
        "edit" => Access::Edit,
        "commands" => Access::Commands,
        other => {
            return Err(format!(
                "access is `read`, `commands` or `edit`, not `{other}`"
            ));
        }
    };
    let agent = Agent {
        id: id.to_string(),
        name: front.name,
        prompt: prompt.strip_suffix('\n').unwrap_or(prompt).to_string(),
        model: ModelChoice {
            model: front.model,
            effort: front.effort,
        },
        access,
        skills: front.skills,
        commands: front.commands,
        mcp: front.mcp,
    };
    check(&agent)?;
    Ok(agent)
}

/// The agents of `dir`, and the built-in ones, which need no file.
pub struct AgentStore {
    dir: PathBuf,
}

impl AgentStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    /// Whether anything, readable or not, stands where the agent's file would.
    fn has_file(&self, id: &str) -> bool {
        !matches!(
            self.path(id).symlink_metadata(),
            Err(e) if e.kind() == ErrorKind::NotFound
        )
    }

    fn read(&self, id: &str) -> Result<Agent, String> {
        let path = self.path(id);
        std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| parse(id, &text))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn entry(&self, id: &str) -> AgentEntry {
        let original = built_in(id);
        let builtin = original.is_some();
        let (read, has_file) = match &original {
            Some(agent) if !self.has_file(id) => (Ok(agent.clone()), false),
            _ => (self.read(id), true),
        };
        let (agent, error) = match read {
            Ok(agent) => (agent, None),
            Err(e) => {
                // The least access for what cannot be read.
                let stand_in = original.clone().unwrap_or_else(|| Agent {
                    id: id.to_string(),
                    name: id.to_string(),
                    prompt: String::new(),
                    model: ModelChoice::default(),
                    access: Access::Read,
                    skills: Vec::new(),
                    commands: Vec::new(),
                    mcp: Vec::new(),
                });
                (stand_in, Some(e))
            }
        };
        AgentEntry {
            changed: builtin && has_file && (error.is_some() || Some(&agent) != original.as_ref()),
            agent,
            builtin,
            error,
        }
    }

    /// Built-ins first, then by name. Fails when the folder cannot be read:
    /// the user's agents would seem to be gone.
    pub fn list(&self) -> Result<Vec<AgentEntry>, String> {
        let files = match std::fs::read_dir(&self.dir) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            files => files.and_then(Iterator::collect),
        };
        let files: Vec<DirEntry> =
            files.map_err(|e| format!("cannot read {}: {e}", self.dir.display()))?;
        let mut own: Vec<AgentEntry> = files
            .iter()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = name.strip_suffix(".md")?;
                // Hidden files are not the user's; a built-in one is listed anyway.
                (!name.starts_with('.') && built_in(id).is_none()).then(|| self.entry(id))
            })
            .collect();
        own.sort_by_cached_key(|e| (e.agent.name.to_lowercase(), e.agent.id.clone()));
        Ok(BUILT_IN
            .iter()
            .map(|id| self.entry(id))
            .chain(own)
            .collect())
    }

    pub fn get(&self, id: &str) -> Result<Agent, String> {
        check_id(id)?;
        if self.has_file(id) {
            self.read(id)
        } else {
            built_in(id).ok_or_else(|| format!("there is no agent `{id}`"))
        }
    }

    pub fn save(&self, agent: &Agent) -> Result<(), String> {
        check(agent)?;
        if built_in(&agent.id).as_ref() == Some(agent) {
            // Without a file it follows the defaults of a newer jirmux.
            return self
                .remove(&agent.id)
                .map_err(|e| format!("cannot save the agent: {e}"));
        }
        let text = write(agent)?;
        private_dir(&self.dir)
            .and_then(|()| write_atomic(&self.path(&agent.id), text.as_bytes()))
            .map_err(|e| format!("cannot save the agent: {e}"))
    }

    /// Back to the built-in agent: its file goes.
    pub fn reset(&self, id: &str) -> Result<(), String> {
        if built_in(id).is_none() {
            return Err(format!("`{id}` is not a built-in agent"));
        }
        self.remove(id)
            .map_err(|e| format!("cannot reset the agent: {e}"))
    }

    /// One that is not there is removed already.
    fn remove(&self, id: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.path(id)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        if built_in(id).is_some() {
            return Err("a built-in agent cannot be deleted".into());
        }
        std::fs::remove_file(self.path(id)).map_err(|e| format!("cannot delete the agent: {e}"))
    }

    /// A free id made of `name`.
    pub fn new_id(&self, name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        // Short enough for a file name, with the number and the extension.
        let mut slug = words.join("-");
        slug.truncate(60);
        let slug = match slug.trim_end_matches('-') {
            "" => "agent",
            s => s,
        };
        // Only a file that is seen: in a directory that cannot be read every id
        // would look taken, and `save` tells what is wrong with it.
        let taken = |id: &str| built_in(id).is_some() || self.path(id).symlink_metadata().is_ok();
        let mut id = slug.to_string();
        let mut n = 1;
        while taken(&id) {
            n += 1;
            id = format!("{slug}-{n}");
        }
        id
    }
}

/// A skill installed on this machine.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Skill {
    /// As Claude Code names it: `<skill>` or `<plugin>:<skill>`.
    pub name: String,
    /// Its `SKILL.md`.
    pub path: PathBuf,
}

/// The skills of `dir`, one folder each, named with `prefix`.
fn skills_in(dir: &Path, prefix: &str, out: &mut Vec<Skill>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path().join("SKILL.md");
        if !name.starts_with('.') && path.is_file() {
            out.push(Skill {
                name: format!("{prefix}{name}"),
                path,
            });
        }
    }
}

/// The user's own skills and those of installed plugins, by name. Claude
/// Code's files are only read.
pub fn skills(home: &Path) -> Vec<Skill> {
    #[derive(Deserialize)]
    struct Installed {
        plugins: serde_json::Map<String, serde_json::Value>,
    }

    let claude = home.join(".claude");
    let mut out = Vec::new();
    skills_in(&claude.join("skills"), "", &mut out);
    let installed = std::fs::read_to_string(claude.join("plugins/installed_plugins.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Installed>(&s).ok());
    for (key, installs) in installed.into_iter().flat_map(|i| i.plugins) {
        let plugin = key.split_once('@').map_or(key.as_str(), |(name, _)| name);
        for install in installs.as_array().into_iter().flatten() {
            if let Some(path) = install.get("installPath").and_then(|p| p.as_str()) {
                skills_in(
                    &Path::new(path).join("skills"),
                    &format!("{plugin}:"),
                    &mut out,
                );
            }
        }
    }
    // A plugin installed for several scopes is told once.
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

#[cfg(test)]
pub mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn store() -> (tempfile::TempDir, AgentStore) {
        let tmp = tempfile::tempdir().unwrap();
        let store = AgentStore::new(tmp.path().join("jirmux/agents"));
        (tmp, store)
    }

    fn custom() -> Agent {
        Agent {
            id: "tester".into(),
            name: "Тестер \"QA\"".into(),
            prompt: "Проверь всё.\n---\nAnd the rest.\n".into(),
            model: ModelChoice {
                model: Some("opus".into()),
                effort: Some("high".into()),
            },
            access: Access::Read,
            skills: vec!["go-tests".into(), "revmux:revmux".into()],
            commands: vec!["go test".into()],
            mcp: vec![McpServer::CodebaseMemory, McpServer::Jira],
        }
    }

    fn ids(store: &AgentStore) -> Vec<String> {
        let list = store.list().unwrap();
        list.into_iter().map(|e| e.agent.id).collect()
    }

    fn entry(store: &AgentStore, id: &str) -> AgentEntry {
        let mut list = store.list().unwrap().into_iter();
        list.find(|e| e.agent.id == id).unwrap()
    }

    fn put(store: &AgentStore, file: &str, text: &str) {
        std::fs::create_dir_all(&store.dir).unwrap();
        std::fs::write(store.dir.join(file), text).unwrap();
    }

    /// The built-in ones.
    pub fn agents() -> Vec<Agent> {
        let all = AgentStore::new("/nowhere".into()).list().unwrap();
        all.into_iter().map(|e| e.agent).collect()
    }

    #[test]
    fn writes_and_reads_an_agent() {
        let (_tmp, store) = store();
        store.save(&custom()).unwrap();
        assert_eq!(store.get("tester"), Ok(custom()));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store.dir), 0o700);
        assert_eq!(mode(&store.dir.join("tester.md")), 0o600);
    }

    #[test]
    fn reads_a_file_written_by_hand() {
        let (_tmp, store) = store();
        put(
            &store,
            "doc.md",
            "\u{feff}---\r\nname = \"Doc\"\r\naccess = \"edit\"\r\n---\r\nWrite docs.\r\n",
        );
        let agent = store.get("doc").unwrap();
        assert_eq!(agent.prompt, "Write docs.");
        assert_eq!(agent.access, Access::Edit);
        assert_eq!(agent.model, ModelChoice::default());
    }

    #[test]
    fn built_ins_need_no_files() {
        let (_tmp, store) = store();
        let list = store.list().unwrap();
        assert_eq!(ids(&store), BUILT_IN);
        assert!(
            list.iter()
                .all(|e| e.builtin && !e.changed && e.error.is_none())
        );
        let architect = store.get("architect").unwrap();
        assert_eq!(architect.access, Access::Read);
        assert_eq!(architect.model.model.as_deref(), Some("opus"));
        assert_eq!(architect.model.effort.as_deref(), Some("high"));
        assert_eq!(architect.mcp, [McpServer::CodebaseMemory, McpServer::Jira]);
        let implementer = store.get("implementer").unwrap();
        assert_eq!(implementer.access, Access::Edit);
        assert_eq!(implementer.model, ModelChoice::default());
        assert!(!store.dir.exists());
    }

    #[test]
    fn unit_qa_runs_only_tests() {
        let unit_qa = built_in("unit-qa").unwrap();
        assert_eq!(unit_qa.access, Access::Commands);
        assert_eq!(
            unit_qa.commands,
            ["go test", "make test", "mise run test", "npm test"]
        );
        assert_eq!(check(&unit_qa), Ok(()));
    }

    #[test]
    fn a_command_is_plain_words() {
        for good in [
            "go test",
            "npm run test:unit",
            "./gradlew test",
            "make -C a t",
        ] {
            assert!(safe_command(good), "{good}");
        }
        for bad in [
            "",
            " go",
            "go  test",
            "go test *",
            "a,b",
            "a)",
            "a;b",
            "$(a)",
            "-x",
            "a\tb",
        ] {
            assert!(!safe_command(bad), "{bad}");
        }
    }

    #[test]
    fn a_changed_built_in_can_be_reset() {
        let (_tmp, store) = store();
        let original = store.get("architect").unwrap();
        let changed = Agent {
            prompt: "Other.".into(),
            ..original.clone()
        };
        store.save(&changed).unwrap();
        assert!(entry(&store, "architect").changed);
        assert_eq!(store.get("architect"), Ok(changed));
        store.reset("architect").unwrap();
        assert!(!entry(&store, "architect").changed);
        assert_eq!(store.get("architect"), Ok(original));
        // Nothing to remove is not a failure.
        store.reset("architect").unwrap();
    }

    #[test]
    fn a_built_in_saved_as_it_was_keeps_no_file() {
        let (_tmp, store) = store();
        let original = store.get("architect").unwrap();
        store.save(&original).unwrap();
        assert!(!store.dir.exists());
        store
            .save(&Agent {
                prompt: "Other.".into(),
                ..original.clone()
            })
            .unwrap();
        assert!(store.has_file("architect"));
        // Typed back by hand: it follows the defaults to come again.
        store.save(&original).unwrap();
        assert!(!store.has_file("architect"));
        assert_eq!(store.get("architect"), Ok(original));
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_told() {
        let (_tmp, store) = store();
        store.save(&custom()).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&store.dir, Permissions::from_mode(mode)).unwrap();
        };
        // Its files can still be opened by name.
        allow(0o300);
        let list = store.list();
        allow(0o700);
        let error = list.unwrap_err();
        assert!(error.contains(&store.dir.display().to_string()), "{error}");
        assert_eq!(store.list().unwrap().len(), BUILT_IN.len() + 1);
    }

    #[test]
    fn a_broken_file_is_told_and_the_rest_listed() {
        let (_tmp, store) = store();
        put(&store, "implementer.md", "garbage");
        let broken = entry(&store, "implementer");
        assert!(broken.error.unwrap().contains("implementer.md"));
        assert_eq!(broken.agent, built_in("implementer").unwrap());
        assert!(broken.builtin && broken.changed);
        assert_eq!(entry(&store, "architect").error, None);
        assert!(
            store
                .get("implementer")
                .unwrap_err()
                .contains("implementer.md")
        );
    }

    #[test]
    fn every_odd_file_is_an_entry_with_an_error() {
        let (_tmp, store) = store();
        let ok = "---\nname = \"A\"\naccess = \"read\"\n";
        put(&store, "extra.md", &format!("{ok}colour = 1\n---\nDo."));
        put(
            &store,
            "shell.md",
            "---\nname = \"A\"\naccess = \"commands\"\ncommands = [\"go test; rm\"]\n---\nDo.",
        );
        put(&store, "flag.md", &format!("{ok}model = \"--x\"\n---\nDo."));
        put(&store, "mute.md", &format!("{ok}---\n"));
        put(&store, "open.md", ok);
        put(&store, "My Agent.md", &format!("{ok}---\nDo."));
        std::fs::write(store.dir.join("bytes.md"), [0xff, 0xfe]).unwrap();
        std::fs::create_dir(store.dir.join("folder.md")).unwrap();
        std::os::unix::fs::symlink("/nowhere", store.dir.join("gone.md")).unwrap();
        // Not agents.
        put(&store, ".hidden.md", "x");
        put(&store, "notes.txt", "x");

        let list = store.list().unwrap();
        let custom = &list[BUILT_IN.len()..];
        let mut names: Vec<_> = custom.iter().map(|e| e.agent.id.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "My Agent", "bytes", "extra", "flag", "folder", "gone", "mute", "open", "shell"
            ]
        );
        for e in custom {
            let error = e.error.as_deref().unwrap();
            assert!(error.contains(&format!("{}.md", e.agent.id)), "{error}");
            assert!(!e.builtin && !e.changed);
            assert!(store.get(&e.agent.id).is_err());
        }
        assert!(entry(&store, "extra").error.unwrap().contains("colour"));
        assert!(
            entry(&store, "shell")
                .error
                .unwrap()
                .contains("`go test; rm`")
        );
    }

    #[test]
    fn a_built_in_whose_file_cannot_be_read_is_told() {
        let (_tmp, store) = store();
        std::fs::create_dir_all(store.dir.join("architect.md")).unwrap();
        assert!(entry(&store, "architect").error.is_some());
        assert!(store.get("architect").is_err());
        assert_eq!(ids(&store), BUILT_IN);
    }

    #[test]
    fn built_ins_come_first_then_the_rest_by_name() {
        let (_tmp, store) = store();
        for (id, name) in [("a", "Zed"), ("b", "amy"), ("c", "Bob")] {
            store
                .save(&Agent {
                    id: id.into(),
                    name: name.into(),
                    ..custom()
                })
                .unwrap();
        }
        assert_eq!(
            ids(&store),
            [
                "architect",
                "implementer",
                "unit-qa",
                "manual-qa",
                "analyst",
                "b",
                "c",
                "a"
            ]
        );
    }

    #[test]
    fn refuses_bad_agents() {
        let (tmp, store) = store();
        let bad = [
            Agent {
                name: "  ".into(),
                ..custom()
            },
            Agent {
                name: "two\nlines".into(),
                ..custom()
            },
            Agent {
                prompt: "\n".into(),
                ..custom()
            },
            Agent {
                id: "../x".into(),
                ..custom()
            },
            Agent {
                id: "".into(),
                ..custom()
            },
            Agent {
                model: ModelChoice {
                    model: Some("--x".into()),
                    effort: None,
                },
                ..custom()
            },
            Agent {
                skills: vec!["a\nb".into()],
                ..custom()
            },
        ];
        for agent in bad {
            assert!(store.save(&agent).is_err(), "{agent:?}");
        }
        assert!(!store.dir.exists() && !tmp.path().join("jirmux/x.md").exists());
        assert!(store.get("../x").is_err());
        assert!(store.delete("../x").is_err());
        assert!(store.delete("architect").is_err());
        assert!(store.reset("tester").is_err());
    }

    #[test]
    fn deletes_an_agent() {
        let (_tmp, store) = store();
        store.save(&custom()).unwrap();
        store.delete("tester").unwrap();
        assert!(store.get("tester").is_err());
        assert!(store.delete("tester").is_err());
    }

    #[test]
    fn ids_do_not_collide() {
        let (_tmp, store) = store();
        assert_eq!(store.new_id("Our QA"), "our-qa");
        store
            .save(&Agent {
                id: "our-qa".into(),
                ..custom()
            })
            .unwrap();
        assert_eq!(store.new_id("Our QA"), "our-qa-2");
        assert_eq!(store.new_id("Тестер"), "agent");
        assert_eq!(store.new_id("  C++ / Go!  "), "c-go");
        // A built-in takes its id without a file.
        assert_eq!(store.new_id("Architect"), "architect-2");
        assert!(store.new_id(&"long ".repeat(100)).len() <= 64);
    }

    #[test]
    fn a_directory_that_cannot_be_read_takes_no_id() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("agents"), "a file").unwrap();
        let store = AgentStore::new(tmp.path().join("agents"));
        assert_eq!(store.new_id("Docs"), "docs");
        assert!(store.save(&custom()).is_err());
    }

    #[test]
    fn finds_skills_of_the_user_and_of_plugins() {
        let home = tempfile::tempdir().unwrap();
        let claude = home.path().join(".claude");
        let skill = |dir: PathBuf| {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), "x").unwrap();
        };
        assert_eq!(skills(home.path()), []);
        skill(claude.join("skills/go-tests"));
        skill(claude.join("skills/.trash"));
        std::fs::create_dir_all(claude.join("skills/no-file")).unwrap();
        let plugin = claude.join("plugins/cache/revmux");
        skill(plugin.join("skills/revmux"));
        let installed = claude.join("plugins/installed_plugins.json");
        std::fs::write(&installed, "not json").unwrap();
        assert_eq!(skills(home.path()).len(), 1);
        // Installed for two scopes: one skill.
        let at = serde_json::json!({ "installPath": plugin });
        std::fs::write(
            &installed,
            serde_json::json!({ "version": 2, "plugins": {
                "revmux@market": [at, at],
                "odd@market": 1,
            } })
            .to_string(),
        )
        .unwrap();
        let found = skills(home.path());
        let names: Vec<_> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["go-tests", "revmux:revmux"]);
        assert_eq!(found[1].path, plugin.join("skills/revmux/SKILL.md"));
    }
}
