//! A task in parts: which steps its run has, and which repositories are whose.

use super::*;
use crate::pipeline::parts::{self, Share};
use crate::pipeline::result::circle;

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
        // A circle can only be in a file changed by hand.
        if self.divides_at().is_none() || !circle(&solution.parts).is_empty() {
            solution.parts.clear();
        }
    }

    /// The parts on the card of a new solution stop to count when an agent begins to
    /// do the task as a whole: the user has to see that before an approval.
    pub(super) fn look_at_offer(&mut self) {
        let Some(mut offered) = self.offered.take() else {
            return;
        };
        let parts = offered.parts.len();
        self.drop_parts(&mut offered);
        self.solution_version += u32::from(offered.parts.len() != parts);
        self.offered = Some(offered);
    }

    /// Gives every part of the approved solution a step. One that has begun stays,
    /// with what it has asked for: it holds commits.
    pub(super) fn divide(&mut self) {
        let (Some(solution), Some(code)) = (&self.approved, self.divides_at()) else {
            return;
        };
        let (whole, code) = (self.whole().clone(), code.id.clone());
        let begun = |share: &Share| self.has_begun(&parts::id_of(&code, share.name()));
        let mut old = parts::shares(&self.scheme);
        for (repo, name) in &self.moved {
            let given = old.iter().any(|s| begun(s) && s.repos.contains(repo));
            if !given && let Some(share) = old.iter_mut().find(|s| s.name() == name) {
                share.repos.push(repo.clone());
            }
        }
        let shares = shares_of(solution, &old, begun);
        let mut moved = BTreeMap::new();
        for share in old.iter().filter(|s| begun(s)) {
            let lost = share.repos[1..].iter();
            let lost = lost.filter(|repo| shares.iter().any(|s| s.name() == *repo));
            moved.extend(lost.map(|repo| (repo.clone(), share.name().to_string())));
        }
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
        (self.scheme, self.undivided, self.moved) = (scheme, undivided, moved);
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
        let part = self.scheme.step(id).filter(|s| s.is_part());
        let own = |p: &&Place| part.is_none_or(|s| s.repos().contains(&p.repo));
        self.places.iter().filter(own).cloned().collect()
    }

    /// Those its chat may change files in: also where it has to commit what is left.
    pub fn places_open_to(&self, id: &str) -> Vec<Place> {
        let left = self.places_left(id).into_iter().cloned();
        self.places_of(id).into_iter().chain(left).collect()
    }

    /// Those looked at when it ends: also what no part has any more.
    pub fn places_to_check(&self, id: &str) -> Vec<Place> {
        let places = self.places.iter().filter(|p| self.owns(id, &p.repo));
        places.chain(self.places_left(id)).cloned().collect()
    }

    /// Those a new solution took away from the part and gave to one that has not
    /// begun: what it has not committed there is still its own.
    pub fn places_left(&self, id: &str) -> Vec<&Place> {
        let part = self.scheme.step(id).filter(|s| s.is_part());
        let left = |p: &&Place| {
            let had = self.moved.get(&p.repo);
            let mut parts = self.scheme.parts();
            let now = parts.find(|s| s.repos().contains(&p.repo));
            part.is_some_and(|s| had == Some(&s.name))
                && now.is_some_and(|s| !self.has_begun(&s.id))
        };
        self.places.iter().filter(left).collect()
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
/// there are, the ones that have begun with all they may be at work in.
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
        // What came before one that is gone comes before those after it.
        while let Some(at) = share.after.iter().position(|name| !names.contains(name)) {
            let gone = share.after.remove(at);
            let before = old.iter().filter(|s| s.name() == gone);
            share.after.extend(before.flat_map(|s| s.after.clone()));
        }
        share.after.sort();
        share.after.dedup();
        let own = share.repos.remove(0);
        share.repos.retain(|repo| !names.contains(repo));
        share.repos.insert(0, own);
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
        // It may be at work there still: who has the repository now comes after it,
        // so it cannot wait for that one.
        let free: Vec<String> = named
            .iter()
            .filter(|name| !lost.iter().any(|repo| waits(&shares, name, repo)))
            .cloned()
            .collect();
        match shares.iter_mut().find(|s| s.name() == old.name()) {
            Some(share) => {
                share.repos.extend(kept);
                if !lost.is_empty() {
                    share.after.retain(|name| free.contains(name));
                }
            }
            None => shares.push(Share {
                repos: [vec![old.name().into()], kept].concat(),
                after: Vec::new(),
            }),
        }
        for share in &mut shares {
            if lost.iter().any(|repo| repo == share.name()) && !share.waits_for(old) {
                share.after.push(old.name().into());
            }
        }
    }
    shares
}

/// The part `name` is `other`, or comes after it, also through others.
fn waits(shares: &[Share], name: &str, other: &str) -> bool {
    let share = shares.iter().find(|s| s.name() == name);
    name == other || share.is_some_and(|s| s.after.iter().any(|name| waits(shares, name, other)))
}
