//! A large task in parts: the step that writes code gives way to one for each part.
//! Pure.

use super::agents::{Access, Agent};
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme};

/// Between the corners of two steps in the diagram.
const COLUMN: i32 = 128;
const ROW: i32 = 80;

/// What one agent of a divided task is given.
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    /// Those it may change; the first one names it.
    pub repos: Vec<String>,
    /// The names of those that have to be done before it.
    pub after: Vec<String>,
}

impl Share {
    pub fn name(&self) -> &str {
        self.repos.first().map_or("", String::as_str)
    }
}

/// The step a task can be divided at: the only one that may change files.
pub fn writer<'a>(scheme: &'a Scheme, agents: &[Agent]) -> Option<&'a PipeStep> {
    let mut edits = scheme
        .steps
        .iter()
        .filter(|s| scheme.access_of(&s.id, agents) == Some(Access::Edit));
    let step = edits.next()?;
    let alone = edits.next().is_none();
    (alone && step.result_kind() == Some(ResultKind::Code)).then_some(step)
}

pub fn id_of(code: &str, name: &str) -> String {
    format!("{code}/{name}")
}

/// What the parts of a scheme were made from.
pub fn shares(scheme: &Scheme) -> Vec<Share> {
    let parts: Vec<&PipeStep> = scheme.steps.iter().filter(|s| s.is_part()).collect();
    let share = |step: &&PipeStep| Share {
        repos: step.repos().to_vec(),
        after: parts
            .iter()
            .filter(|p| step.after.contains(&p.id))
            .map(|p| p.repos()[0].clone())
            .collect(),
    };
    parts.iter().map(share).collect()
}

/// The step may change the repository; any that is no part may. What no part has is
/// the first one's.
pub fn owns(scheme: &Scheme, id: &str, repo: &str) -> bool {
    let parts = || scheme.steps.iter().filter(|s| s.is_part());
    if !parts().any(|s| s.id == id) {
        return true;
    }
    let owner = parts().find(|s| s.repos().iter().any(|r| r == repo));
    owner.or(parts().next()).is_some_and(|s| s.id == id)
}

/// How many parts have to be done one after another before this one.
fn depth(shares: &[Share], share: &Share) -> usize {
    let before = shares.iter().filter(|s| share.after.contains(&s.repos[0]));
    before.map(|s| 1 + depth(shares, s)).max().unwrap_or(0)
}

/// The scheme with a step for each of `shares` in place of the step `code`. They
/// must not wait for each other in a circle.
pub fn divided(scheme: &Scheme, code: &str, shares: &[Share]) -> Scheme {
    let Some(whole) = scheme.step(code) else {
        return scheme.clone();
    };
    let depths: Vec<usize> = shares.iter().map(|s| depth(shares, s)).collect();
    let in_column = |column| depths.iter().filter(|d| **d == column).count();
    let columns = depths.iter().max().map_or(1, |d| d + 1);
    let rows = (0..columns).map(in_column).max().unwrap_or(1);
    let mut steps = Vec::new();
    for step in &scheme.steps {
        if step.id == code {
            for (i, share) in shares.iter().enumerate() {
                let row = depths[..i].iter().filter(|d| **d == depths[i]).count();
                steps.push(part(whole, share, depths[i], row));
            }
            continue;
        }
        let mut step = step.clone();
        if step.after.iter().any(|id| id == code) {
            // What waits for all of them waits for the last ones.
            let last = shares
                .iter()
                .filter(|s| !shares.iter().any(|other| other.after.contains(&s.repos[0])));
            step.after.retain(|id| id != code);
            step.after.extend(last.map(|s| id_of(code, s.name())));
        }
        // Makes room for them.
        if step.pos[0] > whole.pos[0] {
            step.pos[0] += COLUMN * (columns as i32 - 1);
        } else if step.pos[0] == whole.pos[0] && step.pos[1] > whole.pos[1] {
            step.pos[1] += ROW * (rows as i32 - 1);
        }
        steps.push(step);
    }
    Scheme { steps }
}

fn part(whole: &PipeStep, share: &Share, column: usize, row: usize) -> PipeStep {
    let mut step = whole.clone();
    step.id = id_of(&whole.id, share.name());
    step.name = share.name().into();
    let before = share.after.iter().map(|name| id_of(&whole.id, name));
    step.after.extend(before);
    step.pos[0] += COLUMN * column as i32;
    step.pos[1] += ROW * row as i32;
    if let PipeKind::Agent { repos, .. } = &mut step.kind {
        *repos = share.repos.clone();
    }
    step
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::agents::AgentStore;

    fn agents() -> Vec<Agent> {
        let all = AgentStore::new("/nowhere".into()).list().unwrap();
        all.into_iter().map(|e| e.agent).collect()
    }

    fn share(repo: &str, after: &[&str]) -> Share {
        Share {
            repos: vec![repo.into()],
            after: after.iter().map(|a| a.to_string()).collect(),
        }
    }

    fn three() -> Vec<Share> {
        vec![
            share("proto", &[]),
            share("api", &["proto"]),
            share("web", &[]),
        ]
    }

    #[test]
    fn each_part_has_a_step_and_the_checks_wait_for_all() {
        let whole = Scheme::default_scheme();
        let scheme = divided(&whole, "code", &three());
        assert_eq!(scheme.check(&agents()), Ok(()));
        assert!(scheme.step("code").is_none());
        let api = scheme.step("code/api").unwrap();
        assert_eq!(api.after, ["approval", "code/proto"]);
        assert_eq!(api.receives(), ["test-plan"]);
        assert_eq!(scheme.step("code/web").unwrap().after, ["approval"]);
        for check in ["test-check", "review", "lint"] {
            let before = scheme.ancestors(check);
            for repo in ["proto", "api", "web"] {
                assert!(before.contains(&id_of("code", repo)), "{check} {repo}");
            }
        }
        assert_eq!(shares(&scheme), three());
        assert_eq!(shares(&whole), []);
    }

    #[test]
    fn no_step_lies_on_another() {
        let mut whole = Scheme::default_scheme();
        // One of the user's below the code.
        let mut below = whole.step("test-plan").unwrap().clone();
        (below.id, below.pos) = ("below".into(), [384, 160]);
        whole.steps.push(below);
        let scheme = divided(&whole, "code", &three());
        let mut places: Vec<_> = scheme.steps.iter().map(|s| s.pos).collect();
        places.sort();
        places.dedup();
        assert_eq!(places.len(), scheme.steps.len());
        let x = |id: &str| scheme.step(id).unwrap().pos[0];
        assert!(x("code/proto") < x("code/api") && x("code/api") < x("review"));
    }

    #[test]
    fn only_parts_of_other_repositories_stand_side_by_side() {
        let whole = Scheme::default_scheme();
        let mut scheme = divided(&whole, "code", &three());
        let web = scheme.steps.iter_mut().find(|s| s.id == "code/web");
        if let PipeKind::Agent { repos, .. } = &mut web.unwrap().kind {
            repos.push("api".into());
        }
        let e = scheme.check(&agents()).unwrap_err();
        assert!(e.message.contains("at the same time"), "{e:?}");
    }

    #[test]
    fn a_task_is_divided_only_where_one_step_writes() {
        let mut scheme = Scheme::default_scheme();
        assert_eq!(writer(&scheme, &agents()).unwrap().id, "code");
        assert!(writer(&Scheme::analytics(), &agents()).is_none());
        let mut second = scheme.step("code").unwrap().clone();
        second.id = "docs".into();
        scheme.steps.push(second);
        assert!(writer(&scheme, &agents()).is_none());
    }
}
