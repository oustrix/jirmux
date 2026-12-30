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

    /// Whether the parts a solution names count: its scheme has one step to divide,
    /// and nobody has begun to do it as a whole.
    pub(super) fn can_divide(&self) -> bool {
        let code = parts::writer(self.whole(), &self.agents);
        code.is_some_and(|code| !self.has_begun(&code.id))
    }

    /// Those that would not count: nobody is to read of them.
    pub(super) fn drop_parts(&self, solution: &mut Solution) {
        if !self.can_divide() {
            solution.parts.clear();
        }
    }

    /// Gives every part of the approved solution a step. One that has begun stays,
    /// with what it has asked for: it holds commits.
    pub(super) fn divide(&mut self) {
        let Some(solution) = self.approved.as_ref().filter(|_| self.can_divide()) else {
            return;
        };
        let whole = self.whole().clone();
        let Some(code) = parts::writer(&whole, &self.agents).map(|s| s.id.clone()) else {
            return;
        };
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
        let parts = self.scheme.steps.iter().filter(|s| s.is_part());
        parts.filter(|s| self.is(&s.id, PipeState::Working)).count()
    }

    /// See `parts::owns`.
    pub fn owns(&self, id: &str, repo: &str) -> bool {
        parts::owns(&self.scheme, id, repo)
    }

    /// The worktrees the step works in; all of them, but for a part.
    pub fn places_of(&self, id: &str) -> Vec<Place> {
        let places = self.places.iter().filter(|p| self.owns(id, &p.repo));
        places.cloned().collect()
    }

    /// Those of the repositories that another part has.
    pub(super) fn not_free(&self, id: &str, repos: &[WantedRepo]) -> Vec<String> {
        let parts = self.scheme.steps.iter();
        let others = parts.filter(|s| s.is_part() && s.id != id && self.is_part(id));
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
    let named: Vec<Share> = named.collect();
    if !old.iter().any(&begun) {
        return named;
    }
    let mut shares: Vec<Share> = Vec::new();
    if named.is_empty() {
        // The order there is stays.
        let wanted = |name: &str| solution.repos.iter().any(|r| r.name == name);
        let kept = old.iter().filter(|s| begun(s) || wanted(s.name()));
        shares.extend(kept.cloned());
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
        return shares;
    }
    shares.extend(named);
    for old in old.iter().filter(|s| begun(s)) {
        let is_named = |repo: &String| solution.parts.iter().any(|p| p.repo == *repo);
        let more = old.repos.iter().skip(1);
        let (lost, more): (Vec<_>, Vec<_>) = more.cloned().partition(is_named);
        match shares.iter_mut().find(|s| s.name() == old.name()) {
            Some(share) => share.repos.extend(more),
            None => shares.push(Share {
                repos: [vec![old.name().into()], more].concat(),
                after: Vec::new(),
            }),
        }
        // It may be at work there still: who has the repository now comes after it.
        for share in &mut shares {
            if share.name() == old.name() && !lost.is_empty() {
                share.after.clear();
            } else if lost.iter().any(|repo| repo == share.name())
                && !share.after.iter().any(|name| name == old.name())
            {
                share.after.push(old.name().into());
            }
        }
    }
    shares
}
