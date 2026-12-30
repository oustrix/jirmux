//! A task the user has handed over: whether its solution may be accepted without
//! them, and the choices taken with an approved one. Pure.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::result::{Decision, Solution};
use super::stored;

/// The user has handed the task over: its first solution may be accepted by rule.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct HandOver {
    #[ts(type = "number")]
    pub at: i64,
    /// The analysis there was then, which the user may have looked at.
    #[ts(type = "number")]
    pub analysis_at: i64,
    /// Why the approval was given to the user. From then on it is theirs.
    pub hold: Option<Hold>,
    /// What the checks find goes back by itself. Not in a task handed over before
    /// there was a loop.
    #[serde(default)]
    pub fixes: bool,
}

/// Why jirmux does not accept a solution by itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Hold {
    /// Not all of them are clear.
    Decisions,
    Questions,
    /// It tells of a migration or of a change of stored data, in these words: the
    /// model's word that it can be undone is not enough.
    StoredData {
        words: Vec<String>,
    },
    /// It does not list its decisions.
    NotListed,
    /// The task was analysed again since the hand-over, or its analysis is of an
    /// older text.
    TaskChanged,
    /// `Run::discussed`.
    Discussed,
    /// The analysis did not pick these.
    Repos {
        names: Vec<String>,
    },
    /// It could not be made, or may not be; `None`: not about one repository.
    Worktree {
        repo: Option<String>,
        message: String,
    },
}

/// The option the user takes; both by number, from 1.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Pick {
    pub decision: u32,
    pub option: u32,
}

/// The option taken with the approved solution.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Choice {
    pub decision: u32,
    pub option: u32,
    /// Else it is a recommendation the user need not have seen.
    pub by_user: bool,
}

/// What of the user's choices a new solution keeps.
#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Carried {
    pub picks: Vec<Pick>,
    /// "question: option" of those that find no place in it.
    pub lost: Vec<String>,
}

/// What of the solution itself is for the user; the worktrees are looked at later.
pub fn hold_of(solution: &Solution, handed: &HandOver, analysis_at: i64) -> Option<Hold> {
    if solution.decisions.is_none() {
        Some(Hold::NotListed)
    } else if analysis_at > handed.analysis_at {
        Some(Hold::TaskChanged)
    } else if !solution.questions.is_empty() {
        Some(Hold::Questions)
    } else if let Some(hold) = stored_data(solution) {
        Some(hold)
    } else if solution.yours() > 0 {
        Some(Hold::Decisions)
    } else {
        None
    }
}

fn stored_data(solution: &Solution) -> Option<Hold> {
    let words = stored::in_solution(solution);
    (!words.is_empty()).then_some(Hold::StoredData { words })
}

/// What of `hold` is true of `solution`: a later one may not have it any more.
pub fn still(hold: &Hold, solution: &Solution, discussed: bool) -> Option<Hold> {
    let wants = |name: &String| solution.repos.iter().any(|r| r.name == *name);
    let holds = match hold {
        Hold::Decisions => solution.yours() > 0,
        Hold::Questions => !solution.questions.is_empty(),
        Hold::StoredData { .. } => return stored_data(solution),
        Hold::NotListed => solution.decisions.is_none(),
        Hold::TaskChanged => true,
        Hold::Discussed => discussed,
        Hold::Repos { names } => {
            let names: Vec<_> = names.iter().filter(|n| wants(n)).cloned().collect();
            return (!names.is_empty()).then_some(Hold::Repos { names });
        }
        Hold::Worktree { repo, .. } => repo.as_ref().is_none_or(wants),
    };
    holds.then(|| hold.clone())
}

/// What is taken for each decision: the user's pick, or else what is recommended.
/// `kept` are the user's choices from the solution before.
pub fn choose(solution: &Solution, picks: &[Pick], kept: &[Pick]) -> Result<Vec<Choice>, String> {
    let decisions = solution.decisions.as_deref().unwrap_or_default();
    for pick in picks {
        let decision = decisions.iter().find(|d| d.id == pick.decision);
        if decision.is_none_or(|d| d.option(pick.option).is_none()) {
            return Err(format!(
                "The decision {} has no option {}",
                pick.decision, pick.option
            ));
        }
    }
    let taken = |d: &Decision| {
        let pick = picks.iter().find(|p| p.decision == d.id);
        let option = pick.map(|p| p.option).or(d.recommended);
        let option = option.ok_or_else(|| format!("Nothing is chosen for: {}", d.question))?;
        // Also when they go back to what is recommended.
        let theirs = kept.iter().any(|p| p.decision == d.id);
        Ok(Choice {
            decision: d.id,
            option,
            by_user: theirs || !d.is_clear() || d.recommended != Some(option),
        })
    };
    decisions.iter().map(taken).collect()
}

/// The question of a choice and the option taken, in words.
pub fn in_words<'a>(solution: &'a Solution, choice: &Choice) -> Option<(&'a str, &'a str)> {
    let mut decisions = solution.decisions.iter().flatten();
    let decision = decisions.find(|d| d.id == choice.decision)?;
    Some((&decision.question, decision.option(choice.option)?))
}

/// The user's own choices in `old`, found again in `new` by their words. Those of
/// the rule are left to what is recommended now.
pub fn carried(old: &Solution, choices: &[Choice], new: &Solution) -> Carried {
    let mut carried = Carried::default();
    let words = choices.iter().filter(|c| c.by_user);
    for (question, option) in words.filter_map(|c| in_words(old, c)) {
        let there = new.decisions.iter().flatten().find_map(|d| {
            let index = d.options.iter().position(|o| o == option)?;
            (d.question == question).then_some(Pick {
                decision: d.id,
                option: index as u32 + 1,
            })
        });
        match there {
            Some(pick) => carried.picks.push(pick),
            None => carried.lost.push(format!("{question}: {option}")),
        }
    }
    carried
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::result::WantedRepo;

    /// "reversible" and "in scope" as told; the first of two options, if any.
    fn decision(id: u32, recommended: Option<u32>, reversible: bool, in_scope: bool) -> Decision {
        Decision {
            id,
            question: format!("q{id}"),
            options: vec!["a".into(), "b".into()],
            recommended,
            reversible,
            in_scope,
            why: String::new(),
        }
    }

    fn clear(id: u32) -> Decision {
        decision(id, Some(1), true, true)
    }

    fn solution(decisions: Vec<Decision>) -> Solution {
        Solution {
            text: "Do X".into(),
            repos: vec![WantedRepo {
                name: "api".into(),
                why: String::new(),
            }],
            questions: Vec::new(),
            decisions: Some(decisions),
            parts: Vec::new(),
        }
    }

    fn pick(decision: u32, option: u32) -> Pick {
        Pick { decision, option }
    }

    fn choice(decision: u32, option: u32, by_user: bool) -> Choice {
        Choice {
            decision,
            option,
            by_user,
        }
    }

    #[test]
    fn what_holds_a_solution_back() {
        let handed = HandOver {
            at: 10,
            analysis_at: 5,
            hold: None,
            fixes: true,
        };
        let hold = |solution: &Solution, at| hold_of(solution, &handed, at);
        assert_eq!(hold(&solution(vec![]), 5), None);
        assert_eq!(hold(&solution(vec![clear(1), clear(2)]), 5), None);

        // Each beside those that come after it.
        let mut bad = solution(vec![clear(1), decision(2, Some(1), false, true)]);
        assert_eq!(hold(&bad, 5), Some(Hold::Decisions));
        bad.questions = vec!["Which?".into()];
        assert_eq!(hold(&bad, 5), Some(Hold::Questions));
        assert_eq!(hold(&bad, 6), Some(Hold::TaskChanged));
        bad.decisions = None;
        assert_eq!(hold(&bad, 6), Some(Hold::NotListed));

        // Whatever its decisions say.
        for decisions in [vec![clear(1)], vec![decision(1, None, true, true)]] {
            let mut stored = solution(decisions);
            stored.text = "A migration drops it".into();
            let words = vec!["migration".to_string()];
            let held = Hold::StoredData { words };
            assert_eq!(hold(&stored, 5), Some(held.clone()));
            assert_eq!(still(&held, &stored, false), Some(held.clone()));
            stored.text = "Do X".into();
            assert_eq!(still(&held, &stored, false), None);
            stored.text = "A migration drops it".into();
            stored.questions = vec!["Which?".into()];
            assert_eq!(hold(&stored, 5), Some(Hold::Questions));
        }

        for one in [
            decision(1, None, true, true),
            decision(1, Some(1), false, true),
            decision(1, Some(1), true, false),
        ] {
            assert_eq!(hold(&solution(vec![one]), 5), Some(Hold::Decisions));
        }
    }

    #[test]
    fn a_failure_of_no_one_repository_stays_told() {
        let of = |repo: Option<&str>| {
            let hold = Hold::Worktree {
                repo: repo.map(String::from),
                message: "jirmux is busy".into(),
            };
            still(&hold, &solution(vec![]), false).is_some()
        };
        assert!(of(None) && of(Some("api")) && !of(Some("web")));
    }

    #[test]
    fn choices_are_picks_or_recommendations() {
        let of = solution(vec![
            clear(1),
            clear(2),
            decision(3, Some(1), false, true),
            decision(4, None, true, true),
        ]);
        let picks = [pick(1, 1), pick(2, 2), pick(4, 2)];
        assert_eq!(
            choose(&of, &picks, &[]),
            Ok(vec![
                choice(1, 1, false),
                choice(2, 2, true),
                choice(3, 1, true),
                choice(4, 2, true),
            ])
        );
        let e = choose(&of, &[], &[]).unwrap_err();
        assert!(e.contains("q4"), "{e}");
        for wrong in [pick(4, 0), pick(4, 3), pick(5, 1)] {
            assert!(
                choose(&of, &[pick(4, 1), wrong.clone()], &[]).is_err(),
                "{wrong:?}"
            );
        }
        // Theirs before: also when they go back to the recommendation.
        for kept in [pick(1, 1), pick(1, 2)] {
            let choices = choose(&of, &picks, &[kept]).unwrap();
            assert_eq!(choices[0], choice(1, 1, true));
        }
        let older = Solution {
            decisions: None,
            parts: Vec::new(),
            ..of
        };
        assert_eq!(choose(&older, &[], &[]), Ok(vec![]));
    }

    #[test]
    fn the_users_choices_are_carried_over() {
        let old = solution((1..=4).map(clear).collect());
        let choices = [
            choice(1, 2, true),
            choice(2, 2, true),
            choice(3, 2, true),
            choice(4, 1, false),
        ];
        // Others numbers, the options the other way round.
        let mut same = clear(3);
        same.question = "q1".into();
        same.options.reverse();
        let mut other = clear(1);
        other.question = "q2".into();
        other.options[1] = "c".into();
        let new = solution(vec![other, clear(2), same, clear(4)]);
        let new = Solution {
            decisions: new.decisions.map(|mut all| {
                all[1].question = "new".into();
                all
            }),
            ..new
        };
        assert_eq!(
            carried(&old, &choices, &new),
            Carried {
                picks: vec![pick(3, 1)],
                lost: vec!["q2: b".into(), "q3: b".into()],
            }
        );
    }
}
