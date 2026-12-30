//! The scheme: which steps a pipeline has and what follows what, from
//! `pipeline.toml` or built in, and whether it can be run.

use std::collections::{BTreeSet, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::agents::{Access, Agent};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Scheme {
    pub steps: Vec<PipeStep>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PipeStep {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub after: Vec<String>,
    /// Where it stands in the diagram.
    #[serde(default)]
    pub pos: [i32; 2],
    #[serde(flatten)]
    pub kind: PipeKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum PipeKind {
    Analysis,
    Agent {
        agent: String,
        /// What the agent has to do in this step.
        task: String,
        /// Only to lower the agent's.
        access: Option<Access>,
        result: ResultKind,
        /// The steps whose results it is told while it works.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        receives: Vec<String>,
        /// It is one part of a task that was divided, see `parts`: it changes these
        /// repositories and no other. Never in the user's file.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repos: Vec<String>,
    },
    Approval,
    /// The code is reviewed with revmux, which only reads.
    Revmux,
    /// jirmux runs a command where there are new commits: its exit code tells.
    Command {
        /// For the shell, in the worktree.
        command: String,
        /// Only in the repositories that have this file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        when_file: Option<String>,
    },
    Ready,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ResultKind {
    Solution,
    /// What an analytics task ends in: never code.
    Research,
    Code,
    /// What the unit tests must check.
    TestPlan,
    /// Whether they do.
    TestCheck,
    /// What a person has to try on the stand.
    StandPlan,
    /// How the code fits that.
    StandCheck,
    Text,
}

impl ResultKind {
    /// The plan that this is the check of.
    pub fn plan(self) -> Option<ResultKind> {
        match self {
            ResultKind::TestCheck => Some(ResultKind::TestPlan),
            ResultKind::StandCheck => Some(ResultKind::StandPlan),
            _ => None,
        }
    }

    pub fn is_plan(self) -> bool {
        matches!(self, ResultKind::TestPlan | ResultKind::StandPlan)
    }
}

impl PipeKind {
    /// jirmux does it, without an agent and a chat: a check of code that is done.
    pub fn runs_itself(&self) -> bool {
        matches!(self, PipeKind::Revmux | PipeKind::Command { .. })
    }
}

impl PipeStep {
    pub fn result_kind(&self) -> Option<ResultKind> {
        match self.kind {
            PipeKind::Agent { result, .. } => Some(result),
            _ => None,
        }
    }

    pub fn receives(&self) -> &[String] {
        match &self.kind {
            PipeKind::Agent { receives, .. } => receives,
            _ => &[],
        }
    }

    /// Those a part of a divided task may change; empty for any other step.
    pub fn repos(&self) -> &[String] {
        match &self.kind {
            PipeKind::Agent { repos, .. } => repos,
            _ => &[],
        }
    }

    pub fn is_part(&self) -> bool {
        !self.repos().is_empty()
    }

    /// Both are parts, and neither changes what the other does.
    fn is_apart_from(&self, other: &PipeStep) -> bool {
        let shares = |repo| other.repos().contains(repo);
        self.is_part() && other.is_part() && !self.repos().iter().any(shares)
    }
}

/// Only what is new since the task began: what was there before is not its business.
/// It waits for another one that runs, as of another task.
const LINT: &str = r#"golangci-lint run --allow-serial-runners --new-from-rev="$JIRMUX_START""#;

/// Why a scheme cannot be run, and at which step.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct SchemeError {
    pub step: Option<String>,
    pub message: String,
}

/// One step of the file. An unknown key is told rather than skipped: a
/// misspelt one would silently change what the step does.
fn parse_step(number: usize, value: toml::Value) -> Result<PipeStep, String> {
    let toml::Value::Table(table) = value else {
        return Err(format!("step {number} is not a table"));
    };
    let text = |key: &str| table.get(key).and_then(|v| v.as_str());
    let step = text("id").map_or_else(|| format!("step {number}"), |id| format!("step `{id}`"));
    let kind = text("kind").ok_or_else(|| format!("{step}: it has no `kind`"))?;
    let of_kind: &[&str] = match kind {
        "agent" => &["agent", "task", "access", "result", "receives"],
        "analysis" | "approval" | "revmux" | "ready" => &[],
        "command" => &["command", "when_file"],
        "loop" => {
            return Err(format!("{step}: kind `{kind}` is not supported yet"));
        }
        _ => return Err(format!("{step}: unknown kind `{kind}`")),
    };
    for key in table.keys().map(String::as_str) {
        if !["id", "name", "kind", "after", "pos"].contains(&key) && !of_kind.contains(&key) {
            return Err(format!("{step}: unknown key `{key}`"));
        }
    }
    let read: PipeStep = toml::Value::Table(table)
        .try_into()
        .map_err(|e: toml::de::Error| format!("{step}: {}", e.message()))?;
    if read.result_kind() == Some(ResultKind::Research) {
        return Err(format!(
            "{step}: `research` is only for the built-in steps of analytics tasks"
        ));
    }
    Ok(read)
}

fn step(pos: [i32; 2], id: &str, name: &str, after: &[&str], kind: PipeKind) -> PipeStep {
    PipeStep {
        id: id.into(),
        name: name.into(),
        after: after.iter().map(|a| a.to_string()).collect(),
        pos,
        kind,
    }
}

/// With its agent's own access, told no other step's result while it works.
fn agent(agent: &str, task: &str, result: ResultKind) -> PipeKind {
    PipeKind::Agent {
        agent: agent.into(),
        task: task.into(),
        access: None,
        result,
        receives: Vec::new(),
        repos: Vec::new(),
    }
}

impl Scheme {
    /// What runs until the user writes a file of their own.
    pub fn default_scheme() -> Scheme {
        Scheme {
            steps: vec![
                step([0, 40], "analysis", "Analysis", &[], PipeKind::Analysis),
                step(
                    [128, 40],
                    "solution",
                    "Solution",
                    &["analysis"],
                    agent("architect", "Propose a solution.", ResultKind::Solution),
                ),
                step(
                    [256, 40],
                    "approval",
                    "Approval",
                    &["solution"],
                    PipeKind::Approval,
                ),
                step(
                    [384, 0],
                    "test-plan",
                    "Test plan",
                    &["approval"],
                    PipeKind::Agent {
                        agent: "unit-qa".into(),
                        task: "Plan what the unit tests of this task must check. Its code is \
                               being written at the same time: do not look for it."
                            .into(),
                        // It works beside the one who changes the files.
                        access: Some(Access::Read),
                        result: ResultKind::TestPlan,
                        receives: Vec::new(),
                        repos: Vec::new(),
                    },
                ),
                step(
                    [384, 80],
                    "code",
                    "Code",
                    &["approval"],
                    PipeKind::Agent {
                        agent: "implementer".into(),
                        task: "Implement the approved solution.".into(),
                        access: None,
                        result: ResultKind::Code,
                        receives: vec!["test-plan".into()],
                        repos: Vec::new(),
                    },
                ),
                step(
                    [512, 0],
                    "test-check",
                    "Check the tests",
                    &["test-plan", "code"],
                    agent(
                        "unit-qa",
                        "Check that the unit tests cover every point of the test plan, and run them.",
                        ResultKind::TestCheck,
                    ),
                ),
                step(
                    [384, 160],
                    "stand-plan",
                    "Stand plan",
                    &["approval"],
                    agent(
                        "manual-qa",
                        "Plan what a person has to try on the stand when this task is done. Its \
                         code is being written at the same time: go by the solution and do not \
                         look for it.",
                        ResultKind::StandPlan,
                    ),
                ),
                step([512, 80], "review", "Review", &["code"], PipeKind::Revmux),
                step(
                    [512, 160],
                    "lint",
                    "Lint",
                    &["code"],
                    PipeKind::Command {
                        command: LINT.into(),
                        when_file: Some(".golangci.yml".into()),
                    },
                ),
                step(
                    [512, 240],
                    "stand-check",
                    "Check the stand plan",
                    &["stand-plan", "test-plan", "code"],
                    agent(
                        "manual-qa",
                        "Compare the stand plan with the code that was written, and make it exact.",
                        ResultKind::StandCheck,
                    ),
                ),
                step(
                    [640, 40],
                    "ready",
                    "Ready",
                    &["test-check", "review", "lint", "stand-check"],
                    PipeKind::Ready,
                ),
            ],
        }
    }

    /// Of a task that has to end in analytics. No file changes it.
    pub fn analytics() -> Scheme {
        Scheme {
            steps: vec![
                step([0, 0], "analysis", "Analysis", &[], PipeKind::Analysis),
                step(
                    [128, 0],
                    "research",
                    "Research",
                    &["analysis"],
                    agent(
                        "analyst",
                        "Research the task and write its analytics.",
                        ResultKind::Research,
                    ),
                ),
                step(
                    [256, 0],
                    "approval",
                    "Approval",
                    &["research"],
                    PipeKind::Approval,
                ),
                step([384, 0], "ready", "Ready", &["approval"], PipeKind::Ready),
            ],
        }
    }

    /// As the default was before there was a plan for the stand.
    #[cfg(test)]
    pub fn without_stand() -> Scheme {
        Scheme::default_scheme().less(|id| id.starts_with("stand-"))
    }

    /// Without the steps `gone`, and without waiting for them.
    #[cfg(test)]
    pub fn less(mut self, gone: impl Fn(&str) -> bool) -> Scheme {
        self.steps.retain(|s| !gone(&s.id));
        for step in &mut self.steps {
            step.after.retain(|id| !gone(id));
        }
        self
    }

    /// As the default was before there was a command.
    #[cfg(test)]
    pub fn without_command() -> Scheme {
        Scheme::without_stand().less(|id| id == "lint")
    }

    /// Its command is the only check.
    #[cfg(test)]
    pub fn only_command() -> Scheme {
        let mut scheme = Scheme::plain();
        let lint = Scheme::default_scheme().step("lint").unwrap().clone();
        scheme.steps.push(lint);
        for step in &mut scheme.steps {
            if step.kind == PipeKind::Ready {
                step.after = vec!["lint".into()];
            }
        }
        scheme
    }

    /// The plan for the stand is the only check.
    #[cfg(test)]
    pub fn only_stand() -> Scheme {
        let scheme = Scheme::default_scheme().strip_tests();
        scheme.less(|id| id == "lint" || id == "review")
    }

    /// As it was before there was a review.
    #[cfg(test)]
    pub fn without_review() -> Scheme {
        Scheme::without_command().less(|id| id == "review")
    }

    /// The code is reviewed, and no tests are checked.
    #[cfg(test)]
    pub fn without_tests() -> Scheme {
        Scheme::without_command().strip_tests()
    }

    #[cfg(test)]
    pub fn strip_tests(self) -> Scheme {
        let mut scheme = self.less(|id| id.starts_with("test-"));
        for step in &mut scheme.steps {
            if let PipeKind::Agent { receives, .. } = &mut step.kind {
                receives.clear();
            }
        }
        scheme
    }

    /// Without both, as the default of 0.9.0 was.
    #[cfg(test)]
    pub fn plain() -> Scheme {
        let mut scheme = Scheme::without_tests();
        scheme.steps.retain(|s| s.kind != PipeKind::Revmux);
        for step in &mut scheme.steps {
            if step.kind == PipeKind::Ready {
                step.after = vec!["code".into()];
            }
        }
        scheme
    }

    /// Reads a file's text; whether the scheme can be run is for `check`.
    pub fn parse(text: &str) -> Result<Scheme, String> {
        let mut table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let steps = match table.remove("steps") {
            Some(toml::Value::Array(steps)) => steps,
            Some(_) => return Err("`steps` must be `[[steps]]` tables".into()),
            None => Vec::new(),
        };
        if let Some(key) = table.keys().next() {
            return Err(format!("unknown key `{key}`"));
        }
        let steps = steps
            .into_iter()
            .enumerate()
            .map(|(i, step)| parse_step(i + 1, step))
            .collect::<Result<_, _>>()?;
        Ok(Scheme { steps })
    }

    /// The scheme of `path`; the default when there is no file.
    pub fn load(path: &Path) -> Result<Scheme, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Scheme::parse(&text),
            Err(e) if e.kind() == ErrorKind::NotFound && path.symlink_metadata().is_err() => {
                return Ok(Scheme::default_scheme());
            }
            Err(e) => Err(e.to_string()),
        }
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Whether the scheme can be run with these agents; the first fault found.
    pub fn check(&self, agents: &[Agent]) -> Result<(), SchemeError> {
        let at = |step: &PipeStep, message: String| SchemeError {
            step: Some(step.id.clone()),
            message,
        };

        let mut ids = HashSet::new();
        for step in &self.steps {
            if !ids.insert(step.id.as_str()) {
                return Err(at(step, format!("the id `{}` is used twice", step.id)));
            }
        }
        for (kind, name) in [(PipeKind::Analysis, "Analysis"), (PipeKind::Ready, "Ready")] {
            let mut found = self.steps.iter().filter(|s| s.kind == kind);
            if found.next().is_none() {
                return Err(SchemeError {
                    step: None,
                    message: format!("the scheme has no {name} step"),
                });
            }
            if let Some(second) = found.next() {
                return Err(at(second, format!("there can be only one {name} step")));
            }
        }
        for step in &self.steps {
            if let Some(id) = step.after.iter().find(|id| !ids.contains(id.as_str())) {
                return Err(at(
                    step,
                    format!("`after` names `{id}`, there is no such step"),
                ));
            }
        }
        for step in &self.steps {
            if self.ancestors(&step.id).contains(&step.id) {
                return Err(at(step, "its `after` lead back to it in a cycle".into()));
            }
        }

        // With no cycle, a step leads back to Analysis unless its way ends at
        // another root, and on to Ready unless it ends at another step that
        // nothing follows.
        for step in &self.steps {
            match step.kind {
                PipeKind::Analysis if !step.after.is_empty() => {
                    return Err(at(step, "nothing may come before Analysis".into()));
                }
                PipeKind::Analysis => {}
                _ if step.after.is_empty() => {
                    return Err(at(step, "nothing leads to it from Analysis".into()));
                }
                _ => {}
            }
            let ready = |id: &String| self.step(id).is_some_and(|s| s.kind == PipeKind::Ready);
            if step.after.iter().any(ready) {
                return Err(at(step, "nothing may come after Ready".into()));
            }
        }
        let followed: HashSet<&str> = self
            .steps
            .iter()
            .flat_map(|s| s.after.iter().map(String::as_str))
            .collect();
        for step in &self.steps {
            if step.kind != PipeKind::Ready && !followed.contains(step.id.as_str()) {
                return Err(at(step, "it does not lead to Ready".into()));
            }
        }

        for step in &self.steps {
            let PipeKind::Agent {
                agent,
                access,
                result,
                ..
            } = &step.kind
            else {
                continue;
            };
            let Some(found) = agents.iter().find(|a| &a.id == agent) else {
                return Err(at(step, format!("there is no agent `{agent}`")));
            };
            if access.is_some_and(|access| access > found.access) {
                return Err(at(
                    step,
                    format!("its access is more than its agent `{agent}` has"),
                ));
            }
            if *result == ResultKind::Code && access.unwrap_or(found.access) != Access::Edit {
                return Err(at(step, "writing code needs `edit` access".into()));
            }
            if (*result == ResultKind::TestCheck)
                != (access.unwrap_or(found.access) == Access::Commands)
            {
                return Err(at(
                    step,
                    "checking tests needs `commands` access, and nothing else may have it".into(),
                ));
            }
            if matches!(result, ResultKind::StandPlan | ResultKind::StandCheck)
                && access.unwrap_or(found.access) != Access::Read
            {
                return Err(at(step, "a plan for the stand needs `read` access".into()));
            }
        }

        // A run keeps a single approved solution, and a single test plan.
        let brings = |s: &PipeStep, kind| s.result_kind() == Some(kind);
        let solution = |s: &PipeStep| brings(s, ResultKind::Solution);
        for (kind, name) in [
            (ResultKind::Solution, "solution"),
            (ResultKind::Research, "research"),
            (ResultKind::TestPlan, "test plan"),
            (ResultKind::TestCheck, "test check"),
            (ResultKind::StandPlan, "stand plan"),
            (ResultKind::StandCheck, "stand check"),
        ] {
            if let Some(second) = self.steps.iter().filter(|s| brings(s, kind)).nth(1) {
                return Err(at(second, format!("only one {name} step is supported yet")));
            }
        }
        let research = |s: &PipeStep| brings(s, ResultKind::Research);
        if self.steps.iter().any(research) {
            let works = |s: &&PipeStep| {
                let access = self.access_of(&s.id, agents);
                solution(s) || access.is_some_and(Access::uses_places)
            };
            if let Some(step) = self.steps.iter().find(works) {
                let message = "a research ends in no code, so nothing may lead to it";
                return Err(at(step, message.into()));
            }
            if !self.steps.iter().any(|s| s.kind == PipeKind::Approval) {
                return Err(SchemeError {
                    step: None,
                    message: "only the user accepts a research: it needs an approval".into(),
                });
            }
        }
        let review = |s: &&PipeStep| s.kind == PipeKind::Revmux;
        if let Some(second) = self.steps.iter().filter(review).nth(1) {
            return Err(at(second, "only one review step is supported yet".into()));
        }
        // They look at the code of the task, and at nothing that still changes.
        let looks = |s: &&PipeStep| s.kind.runs_itself() || brings(s, ResultKind::StandCheck);
        for step in self.steps.iter().filter(looks) {
            if let PipeKind::Command { command, when_file } = &step.kind {
                if command.trim().is_empty() {
                    return Err(at(step, "it has no `command`".into()));
                }
                let mut parts = when_file.iter().flat_map(|f| Path::new(f).components());
                if when_file.as_ref().is_some_and(|f| f.trim().is_empty())
                    || !parts.all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
                {
                    let message = "`when_file` is a path from the root of the repository";
                    return Err(at(step, message.into()));
                }
            }
            if !self.past_approval(&step.id) {
                return Err(at(step, "an approval must come before it".into()));
            }
            let before = self.ancestors(&step.id);
            let mut before = before.iter().filter_map(|id| self.step(id));
            if !before.any(|s| brings(s, ResultKind::Code)) {
                let message = "a step that writes code must come before it";
                return Err(at(step, message.into()));
            }
        }
        let approval = |s: &PipeStep| s.kind == PipeKind::Approval;
        if let Some(second) = self.steps.iter().filter(|s| approval(s)).nth(1) {
            return Err(at(second, "only one approval step is supported yet".into()));
        }
        for step in self.steps.iter().filter(|s| approval(s)) {
            if !step
                .after
                .iter()
                .any(|id| self.step(id).is_some_and(|s| solution(s) || research(s)))
            {
                return Err(at(
                    step,
                    "an approval must come right after a solution step, or a research".into(),
                ));
            }
        }

        for step in &self.steps {
            let before = self.ancestors(&step.id);
            for id in step.receives() {
                let plan = self
                    .step(id)
                    .is_some_and(|s| brings(s, ResultKind::TestPlan));
                if !brings(step, ResultKind::Code) || !plan {
                    return Err(at(
                        step,
                        "`receives` is for a test plan told to a step that writes code".into(),
                    ));
                }
                if before.contains(id) || self.ancestors(id).contains(&step.id) {
                    return Err(at(
                        step,
                        format!("it receives `{id}` while it works, so neither may come first"),
                    ));
                }
            }
            if brings(step, ResultKind::StandPlan) && !self.past_approval(&step.id) {
                return Err(at(step, "an approval must come before it".into()));
            }
            if brings(step, ResultKind::StandCheck) {
                let mut before = before.iter().filter_map(|id| self.step(id));
                if !before.any(|s| brings(s, ResultKind::StandPlan)) {
                    return Err(at(step, "a stand plan must come before it".into()));
                }
            }
            if brings(step, ResultKind::TestCheck) {
                let has = |kind| {
                    let mut before = before.iter().filter_map(|id| self.step(id));
                    before.any(|s| brings(s, kind))
                };
                if !has(ResultKind::TestPlan) || !has(ResultKind::Code) {
                    return Err(at(
                        step,
                        "a test plan and a step that writes code must come before it".into(),
                    ));
                }
            }
        }

        let edits: Vec<(&PipeStep, BTreeSet<String>)> = self
            .steps
            .iter()
            .filter(|s| {
                self.access_of(&s.id, agents)
                    .is_some_and(Access::uses_places)
            })
            .map(|s| (s, self.ancestors(&s.id)))
            .collect();
        for (step, _) in &edits {
            if !self.past_approval(&step.id) {
                return Err(at(
                    step,
                    "it works in the worktrees, so an approval must come before it".into(),
                ));
            }
        }
        for step in self.steps.iter().filter(looks) {
            let before = self.ancestors(&step.id);
            let beside = edits.iter().find(|(s, before_it)| {
                self.access_of(&s.id, agents) == Some(Access::Edit)
                    && !before.contains(&s.id)
                    && !before_it.contains(&step.id)
            });
            if let Some((beside, _)) = beside {
                let message = format!(
                    "`{}` could change the code at the same time: put one after the other",
                    beside.id
                );
                return Err(at(step, message));
            }
        }
        for (i, (second, before_second)) in edits.iter().enumerate() {
            for (first, before_first) in &edits[..i] {
                if !before_second.contains(&first.id)
                    && !before_first.contains(&second.id)
                    && !first.is_apart_from(second)
                {
                    return Err(at(
                        second,
                        format!(
                            "it and `{}` could work in the worktrees at the same time: put one after the other",
                            first.id
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn step(&self, id: &str) -> Option<&PipeStep> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// Those of a task in parts, in their order.
    pub fn parts(&self) -> impl Iterator<Item = &PipeStep> {
        self.steps.iter().filter(|s| s.is_part())
    }

    /// Every step that must be done before this one. A hand-edited scheme may
    /// have a cycle: each step is visited once, and one on a cycle is among
    /// its own ancestors.
    pub fn ancestors(&self, id: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut left: Vec<&PipeStep> = self.step(id).into_iter().collect();
        while let Some(step) = left.pop() {
            for before in step.after.iter().filter_map(|id| self.step(id)) {
                if found.insert(before.id.clone()) {
                    left.push(before);
                }
            }
        }
        found
    }

    /// Whether an approval is among the ancestors.
    pub fn past_approval(&self, id: &str) -> bool {
        self.ancestors(id)
            .iter()
            .any(|id| self.step(id).is_some_and(|s| s.kind == PipeKind::Approval))
    }

    /// `None` for steps without one and for an unknown one.
    pub fn agent_of<'a>(&self, id: &str, agents: &'a [Agent]) -> Option<&'a Agent> {
        let PipeKind::Agent { agent, .. } = &self.step(id)?.kind else {
            return None;
        };
        agents.iter().find(|a| &a.id == agent)
    }

    /// What an agent step may do; `None` for other steps and unknown agents.
    pub fn access_of(&self, id: &str, agents: &[Agent]) -> Option<Access> {
        let most = self.agent_of(id, agents)?.access;
        let PipeKind::Agent { access, .. } = &self.step(id)?.kind else {
            return None;
        };
        Some(access.map_or(most, |access| access.min(most)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::agents::tests::agents;

    fn step<'a>(s: &'a mut Scheme, id: &str) -> &'a mut PipeStep {
        s.steps.iter_mut().find(|step| step.id == id).unwrap()
    }

    fn after(s: &mut Scheme, id: &str, ids: &[&str]) {
        step(s, id).after = ids.iter().map(|i| i.to_string()).collect();
    }

    fn agent_step(id: &str, after: &[&str], agent: &str, result: ResultKind) -> PipeStep {
        PipeStep {
            id: id.into(),
            name: id.into(),
            after: after.iter().map(|i| i.to_string()).collect(),
            pos: [0, 128],
            kind: PipeKind::Agent {
                agent: agent.into(),
                task: "Do.".into(),
                access: None,
                result,
                receives: Vec::new(),
                repos: Vec::new(),
            },
        }
    }

    /// After these, and before `ready`.
    fn review_step(id: &str, before: &[&str]) -> PipeStep {
        PipeStep {
            kind: PipeKind::Revmux,
            ..agent_step(id, before, "", ResultKind::Text)
        }
    }

    #[test]
    fn the_scheme_for_analytics_ends_in_no_code() {
        let scheme = Scheme::analytics();
        assert_eq!(scheme.check(&agents()), Ok(()));
        let fault = |change: &dyn Fn(&mut Scheme)| {
            let mut scheme = Scheme::analytics();
            change(&mut scheme);
            scheme.check(&agents()).unwrap_err().message
        };
        let before_ready = |s: &mut Scheme, new: PipeStep| {
            after(s, "ready", &["approval", &new.id]);
            s.steps.push(new);
        };
        for (agent, result) in [
            ("architect", ResultKind::Solution),
            ("implementer", ResultKind::Code),
        ] {
            let e = fault(&|s| before_ready(s, agent_step("more", &["approval"], agent, result)));
            assert!(e.contains("no code"), "{e}");
        }
        let e = fault(&|s| {
            s.steps.retain(|s| s.kind != PipeKind::Approval);
            after(s, "ready", &["research"]);
        });
        assert!(e.contains("approval"), "{e}");
        let e = fault(&|s| after(s, "approval", &["analysis"]));
        assert!(!e.is_empty());
        // A run keeps its scheme.
        let json = serde_json::to_string(&scheme).unwrap();
        assert_eq!(serde_json::from_str::<Scheme>(&json).unwrap(), scheme);
        let e = Scheme::parse(
            "[[steps]]\nid = \"r\"\nname = \"R\"\nkind = \"agent\"\nagent = \"analyst\"\n\
             task = \"Do.\"\nresult = \"research\"\n",
        );
        assert!(e.unwrap_err().contains("built-in"));
    }

    #[test]
    fn a_review_step_is_checked() {
        let with = |id: &str, before: &[&str]| with_beside(review_step(id, before));
        assert_eq!(with("review", &["code"]).check(&agents()), Ok(()));
        let fault = |s: Scheme| {
            let e = s.check(&agents()).unwrap_err();
            (e.step.unwrap(), e.message)
        };
        let (step_id, e) = fault(with("review", &["approval"]));
        assert!(step_id == "review" && e.contains("writes code"), "{e}");
        let (_, e) = fault(with("review", &["solution"]));
        assert!(e.contains("approval"), "{e}");
        let mut two = with("review", &["code"]);
        two.steps.push(review_step("again", &["code"]));
        step(&mut two, "ready").after.push("again".into());
        let (step_id, e) = fault(two);
        assert!(step_id == "again" && e.contains("only one"), "{e}");
        // Neither beside one that changes files; before or after it is fine.
        let mut beside = with("review", &["code"]);
        let more = agent_step("more", &["test-check"], "implementer", ResultKind::Code);
        beside.steps.push(more);
        after(&mut beside, "ready", &["more", "review"]);
        let (_, e) = fault(beside.clone());
        assert!(e.contains("at the same time"), "{e}");
        after(&mut beside, "more", &["test-check", "review"]);
        after(&mut beside, "ready", &["more"]);
        assert_eq!(beside.check(&agents()), Ok(()));
    }

    #[test]
    fn a_stand_plan_only_reads_and_its_check_follows_the_code() {
        let fault = |change: fn(&mut Scheme)| {
            let mut scheme = Scheme::only_stand();
            assert_eq!(scheme.check(&agents()), Ok(()));
            change(&mut scheme);
            scheme.check(&agents()).unwrap_err().message
        };
        let e = fault(|s| {
            after(s, "stand-check", &["code"]);
            after(s, "ready", &["stand-check", "stand-plan"]);
        });
        assert!(e.contains("stand plan must come before"), "{e}");
        let e = fault(|s| {
            after(s, "stand-check", &["stand-plan"]);
            after(s, "ready", &["stand-check", "code"]);
        });
        assert!(e.contains("writes code"), "{e}");
        let e = fault(|s| after(s, "stand-plan", &["analysis"]));
        assert!(e.contains("approval"), "{e}");
        let e = fault(|s| {
            let step = s.steps.iter_mut().find(|s| s.id == "stand-plan").unwrap();
            if let PipeKind::Agent { agent, .. } = &mut step.kind {
                *agent = "implementer".into();
            }
        });
        assert!(e.contains("`read` access"), "{e}");
        let e = fault(|s| {
            let more = agent_step("more", &["code"], "implementer", ResultKind::Code);
            s.steps.push(more);
            after(s, "ready", &["stand-check", "more"]);
        });
        assert!(e.contains("at the same time"), "{e}");
    }

    #[test]
    fn a_review_step_is_read_from_a_file() {
        let text =
            "[[steps]]\nid = \"review\"\nname = \"Review\"\nkind = \"revmux\"\nafter = [\"code\"]";
        let scheme = Scheme::parse(text).unwrap();
        assert_eq!(scheme.steps[0].kind, PipeKind::Revmux);
        let e = Scheme::parse(&format!("{text}\nagent = \"x\"")).unwrap_err();
        assert!(e.contains("`agent`"), "{e}");
    }

    #[test]
    fn a_command_step_is_checked() {
        assert_eq!(Scheme::default_scheme().check(&agents()), Ok(()));
        let with = |command: &str, when_file: Option<&str>, before: &[&str]| {
            with_beside(PipeStep {
                kind: PipeKind::Command {
                    command: command.into(),
                    when_file: when_file.map(String::from),
                },
                ..agent_step("lint", before, "", ResultKind::Text)
            })
        };
        let ok = with("make lint", Some("a/go.mod"), &["code"]);
        assert_eq!(ok.check(&agents()), Ok(()));
        for (scheme, expected) in [
            (with(" ", None, &["code"]), "`command`"),
            (with("make", Some("../x"), &["code"]), "`when_file`"),
            (with("make", Some("/x"), &["code"]), "`when_file`"),
            (with("make", Some(""), &["code"]), "`when_file`"),
            (with("make", None, &["solution"]), "approval"),
            (with("make", None, &["approval"]), "writes code"),
        ] {
            let e = scheme.check(&agents()).unwrap_err();
            assert_eq!(e.step.as_deref(), Some("lint"));
            assert!(e.message.contains(expected), "{}", e.message);
        }
        // Several may be, but not beside one that changes files.
        let mut two = ok.clone();
        two.steps.push(PipeStep {
            id: "vet".into(),
            ..two.step("lint").unwrap().clone()
        });
        after(&mut two, "ready", &["test-check", "lint", "vet"]);
        assert_eq!(two.check(&agents()), Ok(()));
        let mut beside = ok;
        let more = agent_step("more", &["test-check"], "implementer", ResultKind::Code);
        beside.steps.push(more);
        after(&mut beside, "ready", &["more", "lint"]);
        let e = beside.check(&agents()).unwrap_err();
        assert!(e.message.contains("at the same time"), "{}", e.message);
    }

    #[test]
    fn a_command_step_is_read_from_a_file() {
        let text =
            "[[steps]]\nid = \"lint\"\nname = \"Lint\"\nkind = \"command\"\ncommand = 'a \"$B\"'";
        let read = |text: &str| Scheme::parse(text).map(|s| s.steps[0].kind.clone());
        let kind = |when_file: Option<&str>| PipeKind::Command {
            command: "a \"$B\"".into(),
            when_file: when_file.map(String::from),
        };
        assert_eq!(read(text), Ok(kind(None)));
        let file = format!("{text}\nwhen_file = \"go.mod\"");
        assert_eq!(read(&file), Ok(kind(Some("go.mod"))));
        assert!(read(&format!("{text}\nagent = \"x\"")).is_err());
        let none = "[[steps]]\nid = \"lint\"\nname = \"Lint\"\nkind = \"command\"";
        assert!(read(none).unwrap_err().contains("command"));
        // As the user may write the built-in one out.
        let scheme = Scheme::default_scheme();
        assert_eq!(
            Scheme::parse(&toml::to_string(&scheme).unwrap()),
            Ok(scheme)
        );
    }

    /// The default without a review, with a second step beside `code`, leading to `ready`.
    fn with_beside(extra: PipeStep) -> Scheme {
        let mut s = Scheme::without_review();
        let id = extra.id.clone();
        step(&mut s, "ready").after.push(id);
        s.steps.push(extra);
        s
    }

    fn set_agent(s: &mut Scheme, id: &str, to: &str) {
        let PipeKind::Agent { agent, .. } = &mut step(s, id).kind else {
            panic!("not an agent step");
        };
        *agent = to.into();
    }

    fn set_result(s: &mut Scheme, id: &str, to: ResultKind) {
        let PipeKind::Agent { result, .. } = &mut step(s, id).kind else {
            panic!("not an agent step");
        };
        *result = to;
    }

    fn set_access(s: &mut Scheme, id: &str, to: Access) {
        let PipeKind::Agent { access, .. } = &mut step(s, id).kind else {
            panic!("not an agent step");
        };
        *access = Some(to);
    }

    fn set_receives(s: &mut Scheme, id: &str, from: &str) {
        let PipeKind::Agent { receives, .. } = &mut step(s, id).kind else {
            panic!("not an agent step");
        };
        *receives = vec![from.into()];
    }

    #[test]
    fn a_scheme_without_unit_qa_can_be_run() {
        let plain = Scheme::plain();
        assert_eq!(plain.check(&agents()), Ok(()));
        // As a `run.json` of 0.9.0 has it.
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("receives"));
        assert_eq!(serde_json::from_str::<Scheme>(&json).unwrap(), plain);
    }

    #[test]
    fn default_is_valid_and_round_trips_through_toml() {
        let mut scheme = Scheme::default_scheme();
        assert_eq!(scheme.check(&agents()), Ok(()));
        let ids: Vec<_> = scheme.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "analysis",
                "solution",
                "approval",
                "test-plan",
                "code",
                "test-check",
                "stand-plan",
                "review",
                "lint",
                "stand-check",
                "ready"
            ]
        );
        set_access(&mut scheme, "code", Access::Read);
        let text = toml::to_string(&scheme).unwrap();
        // A step is one flat table.
        assert!(text.contains("kind = \"agent\""), "{text}");
        assert!(!text.contains("[steps."), "{text}");
        assert_eq!(Scheme::parse(&text), Ok(scheme.clone()));
        // And inside a task's `run.json`.
        for scheme in [scheme, Scheme::default_scheme()] {
            let json = serde_json::to_string(&scheme).unwrap();
            assert_eq!(serde_json::from_str::<Scheme>(&json).unwrap(), scheme);
        }
    }

    #[test]
    fn a_hand_written_step_may_leave_out_after_and_pos() {
        let scheme =
            Scheme::parse("[[steps]]\nid = \"analysis\"\nname = \"A\"\nkind = \"analysis\"\n")
                .unwrap();
        assert_eq!(scheme.steps[0].after, Vec::<String>::new());
        assert_eq!(scheme.steps[0].pos, [0, 0]);
        // Editors of other systems write these.
        let windows =
            "\u{feff}[[steps]]\r\nid = \"analysis\"\r\nname = \"A\"\r\nkind = \"analysis\"\r\n";
        assert_eq!(Scheme::parse(windows), Ok(scheme));
    }

    #[test]
    fn unknown_keys_and_kinds_are_told() {
        let with = |lines: &str| {
            let text = format!("[[steps]]\nid = \"code\"\nname = \"Code\"\n{lines}\n");
            Scheme::parse(&text).unwrap_err()
        };
        let agent = "kind = \"agent\"\nagent = \"implementer\"\ntask = \"Do.\"\n";
        let error = with(&format!("{agent}result = \"code\"\nagnet = \"x\""));
        assert!(
            error.contains("agnet") && error.contains("`code`"),
            "{error}"
        );
        // A key of another kind is as unknown.
        let error = with("kind = \"ready\"\ntask = \"Do.\"");
        assert!(error.contains("`task`"), "{error}");
        let error = with("kind = \"loop\"");
        assert!(
            error.contains("not supported yet") && error.contains("`code`"),
            "{error}"
        );
        let error = with("kind = \"magic\"");
        assert!(
            error.contains("magic") && error.contains("`code`"),
            "{error}"
        );
        let error = with(agent);
        assert!(
            error.contains("result") && error.contains("`code`"),
            "{error}"
        );
        assert!(with("").contains("kind"));
        let error = Scheme::parse("[[steps]]\nkind = \"ready\"\n").unwrap_err();
        assert!(error.contains("step 1"), "{error}");
        assert!(Scheme::parse("stpes = []").unwrap_err().contains("stpes"));
        assert!(Scheme::parse("steps = 1").is_err());
        assert!(Scheme::parse("steps = [1]").is_err());
        assert!(Scheme::parse("not toml").is_err());
    }

    #[test]
    fn no_file_is_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pipeline.toml");
        assert_eq!(Scheme::load(&path), Ok(Scheme::default_scheme()));
        std::fs::write(&path, "nonsense").unwrap();
        assert!(Scheme::load(&path).unwrap_err().contains("pipeline.toml"));
        std::fs::remove_file(&path).unwrap();
        // A link that leads nowhere is the user's file, not the lack of one.
        std::os::unix::fs::symlink("/nowhere", &path).unwrap();
        assert!(Scheme::load(&path).is_err());
    }

    #[test]
    fn check_names_the_step() {
        type Change = fn(&mut Scheme);
        let table: [(&str, Change, &[&str], &str); 27] = [
            (
                "two steps `code`",
                |s| s.steps.push(s.step("code").unwrap().clone()),
                &["code"],
                "used twice",
            ),
            (
                "after an unknown step",
                |s| after(s, "code", &["nope"]),
                &["code"],
                "nope",
            ),
            (
                "unknown agent",
                |s| set_agent(s, "code", "ghost"),
                &["code"],
                "ghost",
            ),
            (
                "a cycle",
                |s| after(s, "solution", &["analysis", "code"]),
                &["solution", "code"],
                "cycle",
            ),
            (
                "a step nothing leads to",
                |s| *s = with_beside(agent_step("lonely", &[], "architect", ResultKind::Text)),
                &["lonely"],
                "Analysis",
            ),
            (
                "a step that does not lead to ready",
                |s| {
                    s.steps
                        .push(agent_step("end", &["code"], "architect", ResultKind::Text))
                },
                &["end"],
                "Ready",
            ),
            (
                "no approval",
                |s| {
                    s.steps.retain(|step| step.id != "approval");
                    after(s, "code", &["solution"]);
                    after(s, "test-plan", &["solution"]);
                },
                &["code"],
                "approval",
            ),
            (
                "approval after a text step",
                |s| set_result(s, "solution", ResultKind::Text),
                &["approval"],
                "solution",
            ),
            (
                "two edit steps at once",
                |s| {
                    *s = with_beside(agent_step(
                        "more",
                        &["approval"],
                        "implementer",
                        ResultKind::Code,
                    ))
                },
                &["more"],
                "at the same time",
            ),
            (
                "more access than the agent",
                |s| set_access(s, "solution", Access::Edit),
                &["solution"],
                "more than its agent",
            ),
            (
                "code with a read agent",
                |s| set_agent(s, "code", "architect"),
                &["code"],
                "edit",
            ),
            (
                "no ready",
                |s| s.steps.retain(|step| step.id != "ready"),
                &[],
                "Ready",
            ),
            (
                "no analysis",
                |s| {
                    s.steps.retain(|step| step.id != "analysis");
                    after(s, "solution", &[]);
                },
                &[],
                "Analysis",
            ),
            (
                "two ready steps",
                |s| {
                    let mut second = s.step("ready").unwrap().clone();
                    second.id = "done".into();
                    s.steps.push(second);
                },
                &["done"],
                "only one",
            ),
            (
                "something before analysis",
                |s| after(s, "analysis", &["ready"]),
                &["analysis", "solution"],
                "cycle",
            ),
            (
                "a root before analysis",
                |s| {
                    s.steps
                        .push(agent_step("first", &[], "architect", ResultKind::Text));
                    after(s, "analysis", &["first"]);
                },
                &["analysis"],
                "before Analysis",
            ),
            (
                "something after ready",
                |s| {
                    s.steps.push(agent_step(
                        "late",
                        &["ready"],
                        "architect",
                        ResultKind::Text,
                    ))
                },
                &["late"],
                "after Ready",
            ),
            (
                "a second solution",
                |s| {
                    *s = with_beside(agent_step(
                        "other",
                        &["analysis"],
                        "architect",
                        ResultKind::Solution,
                    ))
                },
                &["other"],
                "only one solution step is supported yet",
            ),
            (
                "a second approval",
                |s| {
                    let mut second = s.step("approval").unwrap().clone();
                    second.id = "again".into();
                    step(s, "ready").after.push("again".into());
                    s.steps.push(second);
                },
                &["again"],
                "only one approval step is supported yet",
            ),
            (
                "a second test plan",
                |s| {
                    let mut second = s.step("test-plan").unwrap().clone();
                    second.id = "again".into();
                    step(s, "ready").after.push("again".into());
                    s.steps.push(second);
                },
                &["again"],
                "only one test plan step is supported yet",
            ),
            (
                "tests run beside the code being written",
                |s| {
                    after(s, "test-check", &["test-plan"]);
                    step(s, "ready").after.push("code".into());
                },
                &["test-check"],
                "must come before",
            ),
            (
                "tests checked without a plan",
                |s| {
                    after(s, "test-check", &["code"]);
                    step(s, "ready").after.push("test-plan".into());
                },
                &["test-check"],
                "must come before",
            ),
            (
                "tests checked by one who only reads",
                |s| set_access(s, "test-check", Access::Read),
                &["test-check"],
                "`commands`",
            ),
            (
                "a plan received by one who waits for it",
                |s| after(s, "code", &["approval", "test-plan"]),
                &["code"],
                "neither may come first",
            ),
            (
                "a solution received",
                |s| set_receives(s, "code", "solution"),
                &["code"],
                "`receives` is for",
            ),
            (
                "a plan received by a check",
                |s| set_receives(s, "test-check", "test-plan"),
                &["test-check"],
                "`receives` is for",
            ),
            (
                "commands for anything but the check",
                |s| {
                    *s = with_beside(agent_step(
                        "try",
                        &["analysis"],
                        "unit-qa",
                        ResultKind::Text,
                    ))
                },
                &["try"],
                "nothing else may have it",
            ),
        ];
        let agents = agents();
        for (case, change, steps, message) in table {
            let mut scheme = Scheme::without_review();
            change(&mut scheme);
            let error = scheme.check(&agents).expect_err(case);
            match &error.step {
                Some(id) => assert!(steps.contains(&id.as_str()), "{case}: {error:?}"),
                None => assert!(steps.is_empty(), "{case}: {error:?}"),
            }
            assert!(error.message.contains(message), "{case}: {error:?}");
        }
    }

    #[test]
    fn edit_steps_one_after_another_are_fine() {
        let mut scheme = Scheme::without_review();
        scheme.steps.push(agent_step(
            "more",
            &["test-check"],
            "implementer",
            ResultKind::Code,
        ));
        after(&mut scheme, "ready", &["more"]);
        assert_eq!(scheme.check(&agents()), Ok(()));
        // Lowered to `read`, a step may run beside one that writes.
        let mut scheme = with_beside(agent_step(
            "notes",
            &["approval"],
            "implementer",
            ResultKind::Text,
        ));
        set_access(&mut scheme, "notes", Access::Read);
        assert_eq!(scheme.check(&agents()), Ok(()));
    }

    #[test]
    fn tells_what_is_before_a_step_and_what_it_may_do() {
        let agents = agents();
        let mut scheme = Scheme::default_scheme();
        assert_eq!(scheme.step("code").unwrap().name, "Code");
        assert_eq!(scheme.step("nope"), None);
        let before: Vec<_> = scheme.ancestors("code").into_iter().collect();
        assert_eq!(before, ["analysis", "approval", "solution"]);
        assert!(scheme.ancestors("nope").is_empty());
        assert!(scheme.past_approval("code") && scheme.past_approval("ready"));
        assert!(!scheme.past_approval("approval") && !scheme.past_approval("solution"));
        assert_eq!(scheme.access_of("solution", &agents), Some(Access::Read));
        assert_eq!(scheme.access_of("code", &agents), Some(Access::Edit));
        assert_eq!(scheme.access_of("approval", &agents), None);
        assert_eq!(scheme.access_of("code", &[]), None);
        set_access(&mut scheme, "code", Access::Read);
        assert_eq!(scheme.access_of("code", &agents), Some(Access::Read));
        // A step cannot raise it.
        set_access(&mut scheme, "solution", Access::Edit);
        assert_eq!(scheme.access_of("solution", &agents), Some(Access::Read));
    }

    #[test]
    fn a_cycle_ends() {
        let mut scheme = Scheme::default_scheme();
        after(&mut scheme, "analysis", &["analysis", "ready"]);
        assert_eq!(scheme.ancestors("code").len(), 11);
        assert!(scheme.past_approval("analysis"));
        assert_eq!(scheme.access_of("code", &agents()), Some(Access::Edit));
        assert!(scheme.check(&agents()).is_err());
    }
}
