//! The loop: whether what the checks have found goes back to the one who writes the
//! code by itself, three times at most. Pure.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Commits;

/// Messages of findings the rule sends before it asks the user.
pub const ROUNDS: u32 = 3;

/// Why the loop has called the user. From then on it is theirs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LoopHold {
    Rounds,
    /// Something was to be fixed, and nothing was committed.
    NoCommit,
    /// Not less was found than before, and some of it in the same place.
    NoProgress,
    /// It was analysed again after the approval.
    TaskChanged,
}

/// Where a grave finding is: what tells whether it is the one of before.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    /// Of the test plan.
    Point(u32),
    /// Of the plan for the stand.
    Stand(u32),
    Failure(String),
    /// Another output is of another failure: the exit code alone does not tell that
    /// less is left.
    Command {
        step: String,
        repo: String,
        output: String,
    },
    File {
        repo: String,
        file: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Fixing {
    /// Sent by the rule since the user has last decided.
    pub rounds: u32,
    /// The grave ones of the last round, and the commits they were found in.
    #[ts(skip)]
    pub last: Vec<Spot>,
    #[ts(skip)]
    pub at: Commits,
    /// The user is asked about it.
    pub hold: Option<LoopHold>,
    /// What is found is the user's to decide about, until they let the loop go on.
    #[ts(skip)]
    pub users: bool,
    /// The analysis the user knew when they decided last: another one is a change
    /// of the task.
    #[ts(skip)]
    pub known_analysis: i64,
    /// So many tokens the user lets the reviews use, above the setting.
    #[ts(skip)]
    pub allowed: u64,
}

/// What the checks have found, once all have ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub grave: Vec<Spot>,
    pub minor: usize,
    pub disputes: usize,
    pub commits: Commits,
    /// The task was analysed again after the approval, the last time then.
    pub changed_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Next {
    /// Another round.
    Send,
    Hold(LoopHold),
    /// Nothing is left but what the one who writes the code disputes.
    Disputes,
    /// Nothing that is worth a round.
    Clear,
}

impl Fixing {
    /// The user has just decided what is to be done.
    pub fn anew(&self, analysis_at: i64) -> Fixing {
        Fixing {
            known_analysis: analysis_at,
            allowed: self.allowed,
            ..Fixing::default()
        }
    }

    /// The user has decided what to do about `hold`.
    pub fn answer(&mut self) {
        self.users |= self.hold.take().is_some();
    }

    pub fn is_off(&self) -> bool {
        self.hold.is_some() || self.users
    }

    /// What was found goes back, by the rule or by the user.
    pub fn sent(&mut self, facts: Facts) {
        self.last = facts.grave;
        self.at = facts.commits;
    }
}

/// Of a loop that is not off.
pub fn next(fixing: &Fixing, facts: &Facts) -> Next {
    let begun = fixing.rounds > 0;
    if facts.grave.is_empty() && (begun || facts.minor == 0) {
        match facts.disputes {
            0 => Next::Clear,
            _ => Next::Disputes,
        }
    } else if facts
        .changed_at
        .is_some_and(|at| at > fixing.known_analysis)
    {
        Next::Hold(LoopHold::TaskChanged)
    } else if begun && facts.commits == fixing.at {
        Next::Hold(LoopHold::NoCommit)
    } else if fixing.rounds >= ROUNDS {
        Next::Hold(LoopHold::Rounds)
    } else if begun && stuck(&fixing.last, &facts.grave) {
        Next::Hold(LoopHold::NoProgress)
    } else {
        Next::Send
    }
}

fn stuck(last: &[Spot], now: &[Spot]) -> bool {
    now.len() >= last.len() && now.iter().any(|spot| last.contains(spot))
}

/// Whether the loop may have the code reviewed once more: `used` by the reviews of
/// the run, `limit` of the settings. The first review is always made.
pub fn may_review(fixing: &Fixing, used: u64, limit: u64, first: bool) -> bool {
    first || used < limit.max(fixing.allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Spot {
        Spot::File {
            repo: "api".into(),
            file: name.into(),
        }
    }

    fn at(commit: &str) -> Commits {
        Commits::from([("api".into(), commit.into())])
    }

    fn facts(grave: &[Spot], minor: usize) -> Facts {
        Facts {
            grave: grave.to_vec(),
            minor,
            commits: at("b"),
            ..Facts::default()
        }
    }

    /// After so many rounds, the last with these.
    fn after(rounds: u32, last: &[Spot]) -> Fixing {
        Fixing {
            rounds,
            last: last.to_vec(),
            at: at("a"),
            ..Fixing::default()
        }
    }

    #[test]
    fn minor_ones_go_only_with_the_first_round() {
        let first = Fixing::default();
        assert_eq!(next(&first, &facts(&[], 1)), Next::Send);
        assert_eq!(next(&first, &facts(&[], 0)), Next::Clear);
        assert_eq!(next(&after(1, &[]), &facts(&[], 1)), Next::Clear);
        assert_eq!(next(&after(1, &[]), &facts(&[file("a")], 1)), Next::Send);
    }

    #[test]
    fn disputes_come_last() {
        let with = |grave: &[Spot], minor| Facts {
            disputes: 1,
            ..facts(grave, minor)
        };
        assert_eq!(next(&after(1, &[]), &with(&[], 1)), Next::Disputes);
        assert_eq!(next(&after(1, &[]), &with(&[file("a")], 0)), Next::Send);
        // Also after the last round, and without a commit.
        assert_eq!(next(&after(3, &[]), &with(&[], 0)), Next::Disputes);
        let same = Facts {
            commits: at("a"),
            ..with(&[], 0)
        };
        assert_eq!(next(&after(1, &[]), &same), Next::Disputes);
    }

    #[test]
    fn a_task_that_has_changed_is_the_users() {
        let changed = |at| Facts {
            changed_at: Some(at),
            ..facts(&[file("a")], 0)
        };
        let known = Fixing {
            known_analysis: 7,
            ..Fixing::default()
        };
        assert_eq!(next(&known, &changed(8)), Next::Hold(LoopHold::TaskChanged));
        assert_eq!(next(&known, &changed(7)), Next::Send);
        // Nothing is to be sent: it holds nobody up.
        let clear = Facts {
            grave: vec![],
            ..changed(8)
        };
        assert_eq!(next(&known, &clear), Next::Clear);
    }

    #[test]
    fn without_a_commit_nothing_was_fixed() {
        let same = Facts {
            commits: at("a"),
            ..facts(&[file("b")], 0)
        };
        assert_eq!(
            next(&after(1, &[file("a")]), &same),
            Next::Hold(LoopHold::NoCommit)
        );
        // Nobody was asked for one yet.
        assert_eq!(next(&Fixing::default(), &same), Next::Send);
    }

    #[test]
    fn three_rounds_and_no_more() {
        let left = facts(&[file("z")], 0);
        let last = [file("a"), file("b")];
        assert_eq!(next(&after(2, &last), &left), Next::Send);
        assert_eq!(next(&after(3, &last), &left), Next::Hold(LoopHold::Rounds));
    }

    #[test]
    fn as_many_in_the_same_place_are_no_progress() {
        let no_progress = Next::Hold(LoopHold::NoProgress);
        let last = [file("a"), file("b")];
        // As many, or more, and one where one was.
        assert_eq!(
            next(&after(1, &last), &facts(&[file("a"), file("c")], 0)),
            no_progress
        );
        let more = facts(&[file("c"), file("d"), file("b")], 0);
        assert_eq!(next(&after(1, &last), &more), no_progress);
        // Fewer, or all elsewhere.
        assert_eq!(next(&after(1, &last), &facts(&[file("a")], 0)), Next::Send);
        let elsewhere = facts(&[file("c"), file("d")], 0);
        assert_eq!(next(&after(1, &last), &elsewhere), Next::Send);
        let command = |output: &str| Spot::Command {
            step: "lint".into(),
            repo: "api".into(),
            output: output.into(),
        };
        let less = facts(&[command("1 issue")], 0);
        assert_eq!(next(&after(1, &[command("2 issues")]), &less), Next::Send);
        for spot in [Spot::Point(2), Spot::Failure("TestA".into()), command("1")] {
            let same = facts(std::slice::from_ref(&spot), 0);
            assert_eq!(next(&after(1, &[spot]), &same), no_progress);
        }
        assert_eq!(
            next(&after(1, &[Spot::Point(1)]), &facts(&[Spot::Point(2)], 0)),
            Next::Send
        );
    }

    #[test]
    fn the_tokens_are_limited_but_for_the_first_review() {
        let none = Fixing::default();
        assert!(may_review(&none, 50, 10, true));
        assert!(may_review(&none, 9, 10, false));
        assert!(!may_review(&none, 10, 10, false));
        let more = Fixing {
            allowed: 60,
            ..Fixing::default()
        };
        assert!(may_review(&more, 59, 10, false) && !may_review(&more, 60, 10, false));
        // What the user allowed earlier is not less than the settings say now.
        assert!(may_review(&more, 70, 80, false));
    }
}
