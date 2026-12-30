//! A task in parts: which steps its run has, and which repositories are whose.

use super::*;
use crate::pipeline::parts::{self, Share};

impl Run {
    /// The scheme as it was before the task was divided.
    fn whole(&self) -> &Scheme {
        self.undivided.as_ref().unwrap_or(&self.scheme)
    }

    fn has_begun(&self, id: &str) -> bool {
        self.steps.get(id).is_some_and(|s| s.started_at.is_some())
    }

    /// The step to divide the task at, while the parts a solution names count: nobody
    /// has begun to do it as a whole.
    fn divides_at(&self) -> Option<&PipeStep> {
        let code = parts::writer(self.whole(), &self.agents)?;
        (!self.has_begun(&code.id)).then_some(code)
    }

    /// Those that would not count: nobody is to read of them.
    pub(super) fn drop_parts(&self, solution: &mut Solution) {
        if self.divides_at().is_none() {
            solution.parts.clear();
        }
    }

    /// Gives every part of the approved solution a step. One that has begun stays,
    /// with what it has asked for: it holds commits.
    pub(super) fn divide(&mut self) {
        let (Some(solution), Some(code)) = (&self.approved, self.divides_at()) else {
            return;
        };
        let (whole, code) = (self.whole().clone(), code.id.clone());
        let begun = |share: &Share| self.has_begun(&parts::id_of(&code, share.name()));
        let shares = shares_of(solution, &parts::shares(&self.scheme), begun);
        let (scheme, undivided) = match shares.is_empty() {
            true => (whole, None),
            false => (parts::divided(&whole, &code, &shares), Some(whole)),
        };
        // Only a scheme that nobody would write has an id that is taken.
        if scheme.check(&self.agents).is_err() {
            return;
        }
        self.steps.retain(|id, _| scheme.step(id).is_some());
        for step in &scheme.steps {
            self.steps.entry(step.id.clone()).or_default();
        }
        (self.scheme, self.undivided) = (scheme, undivided);
    }

    /// The step is one part of the task.
    pub fn is_part(&self, id: &str) -> bool {
        self.scheme.step(id).is_some_and(PipeStep::is_part)
    }

    /// The parts that are being written.
    pub fn parts_at_work(&self) -> usize {
        let parts = self.scheme.parts();
        parts.filter(|s| self.is(&s.id, PipeState::Working)).count()
    }

    /// See `parts::owns`.
    pub fn owns(&self, id: &str, repo: &str) -> bool {
        parts::owns(&self.scheme, id, repo)
    }

    /// The points of the plan that the step has to have tests for.
    pub fn plan_for(&self, id: &str, plan: &TestPlan) -> TestPlan {
        let mut plan = plan.clone();
        plan.points.retain(|p| self.owns(id, &p.repo));
        plan
    }

    /// The worktrees the step works in; all of them, but for a part.
    pub fn places_of(&self, id: &str) -> Vec<Place> {
        let places = self.places.iter().filter(|p| self.owns(id, &p.repo));
        places.cloned().collect()
    }

    /// Those of the repositories that another part has.
    pub(super) fn not_free(&self, id: &str, repos: &[WantedRepo]) -> Vec<String> {
        if !self.is_part(id) {
            return Vec::new();
        }
        let others = self.scheme.parts().filter(|s| s.id != id);
        let taken: Vec<&String> = others.flat_map(|s| s.repos()).collect();
        let names = repos.iter().map(|r| &r.name);
        names.filter(|n| taken.contains(n)).cloned().collect()
    }

    /// Of what the user has let the step have.
    pub(super) fn give(&mut self, id: &str, more: &[String]) {
        let step = self.scheme.steps.iter_mut().find(|s| s.id == id);
        if let Some(step) = step.filter(|s| s.is_part())
            && let PipeKind::Agent { repos, .. } = &mut step.kind
        {
            let new = more.iter().filter(|r| !repos.contains(r));
            let new: Vec<_> = new.cloned().collect();
            repos.extend(new);
        }
    }
}

/// What the parts are after `solution`; empty: the task is not divided. `old`: those
/// there are.
fn shares_of(solution: &Solution, old: &[Share], begun: impl Fn(&Share) -> bool) -> Vec<Share> {
    let named = solution.parts.iter().map(|p| Share {
        repos: vec![p.repo.clone()],
        after: p.after.clone(),
    });
    if !old.iter().any(&begun) {
        named.collect()
    } else if solution.parts.is_empty() {
        in_old_order(solution, old, begun)
    } else {
        with_begun(named.collect(), old.iter().filter(|s| begun(s)))
    }
}

/// The new solution names no parts: the order there is stays, and what is new comes
/// last.
fn in_old_order(solution: &Solution, old: &[Share], begun: impl Fn(&Share) -> bool) -> Vec<Share> {
    let wanted = |name: &str| solution.repos.iter().any(|r| r.name == name);
    let kept = old.iter().filter(|s| begun(s) || wanted(s.name()));
    let mut shares: Vec<Share> = kept.cloned().collect();
    let names: Vec<String> = shares.iter().map(|s| s.name().into()).collect();
    for share in &mut shares {
        share.after.retain(|name| names.contains(name));
    }
    for repo in &solution.repos {
        if !shares.iter().any(|s| s.repos.contains(&repo.name)) {
            shares.push(Share {
                repos: vec![repo.name.clone()],
                after: names.clone(),
            });
        }
    }
    shares
}

/// The new parts, and those that have begun, each with what it was given beside its
/// own repository.
fn with_begun<'a>(mut shares: Vec<Share>, begun: impl Iterator<Item = &'a Share>) -> Vec<Share> {
    let named: Vec<String> = shares.iter().map(|s| s.name().into()).collect();
    for old in begun {
        let given = old.repos[1..].iter().cloned();
        let (lost, kept): (Vec<_>, Vec<_>) = given.partition(|repo| named.contains(repo));
        match shares.iter_mut().find(|s| s.name() == old.name()) {
            Some(share) => share.repos.extend(kept),
            None => shares.push(Share {
                repos: [vec![old.name().into()], kept].concat(),
                after: Vec::new(),
            }),
        }
        if lost.is_empty() {
            continue;
        }
        // It may be at work there still: who has the repository now comes after it.
        for share in &mut shares {
            if share.name() == old.name() {
                share.after.clear();
            } else if lost.iter().any(|repo| repo == share.name()) && !share.waits_for(old) {
                share.after.push(old.name().into());
            }
        }
    }
    shares
}
