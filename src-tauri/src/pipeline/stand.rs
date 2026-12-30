//! The plan of what a person tries on the stand, and how the code fits it: what both
//! have to hold, what becomes a finding, and the text that is copied. Pure.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Place;
use super::findings::{Finding, Severity, Stand};

/// What has to be tried on the stand.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct StandPlan {
    #[serde(default)]
    pub points: Vec<StandPoint>,
    /// What the stand needs before the first point, in Markdown.
    #[serde(default)]
    pub prepare: String,
    /// What the agent could not find out, such as an address.
    #[serde(default)]
    pub unknown: Vec<String>,
    /// Why there is nothing to try.
    #[serde(default)]
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct StandPoint {
    /// Given by the agent, and the same in every later plan.
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub check: String,
    /// Markdown, one after another. A plan made before the code may have none.
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub why: String,
}

/// The plan as it is after the code was read.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct StandCheck {
    #[serde(default)]
    pub points: Vec<PointInCode>,
    #[serde(default)]
    pub prepare: String,
    #[serde(default)]
    pub unknown: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct PointInCode {
    #[serde(flatten)]
    pub point: StandPoint,
    pub verdict: Fits,
    /// What has changed, or how the code differs.
    #[serde(default)]
    pub note: String,
    /// What the plan expected before, where that was changed; set by jirmux.
    #[serde(default)]
    pub was: String,
    /// Where the code differs.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Fits {
    Holds,
    /// Otherwise than planned, and the solution allows it: the point follows the code.
    Changed,
    /// It contradicts the solution.
    Differs,
    /// The plan did not have it.
    Added,
}

impl StandPlan {
    /// As an agent has written it, or why it cannot be taken.
    pub fn read(mut self) -> Result<StandPlan, String> {
        whole(self.points.iter_mut())?;
        if self.points.is_empty() && self.text.trim().is_empty() {
            return Err("`points` is empty: then say in `text` why there is nothing to try".into());
        }
        Ok(self)
    }
}

impl StandCheck {
    /// See `StandPlan::read`.
    pub fn read(mut self) -> Result<StandCheck, String> {
        whole(self.points.iter_mut().map(|p| &mut p.point))?;
        for p in &mut self.points {
            let id = p.point.id;
            // Only jirmux knows what the plan was.
            p.was.clear();
            p.repo = p.repo.trim().into();
            p.file = p.file.trim().into();
            if p.point.steps.is_empty() {
                return Err(format!("`points`: the point {id} has no `steps`"));
            }
            if matches!(p.verdict, Fits::Changed | Fits::Differs) && p.note.trim().is_empty() {
                return Err(format!(
                    "`points`: the point {id} does not say in `note` what is different"
                ));
            }
            if p.verdict == Fits::Differs && p.file.is_empty() {
                return Err(format!(
                    "`points`: the point {id} `differs` and does not name the `file`"
                ));
            }
        }
        Ok(self)
    }

    /// Why the check cannot be taken, though its form is right.
    pub fn fault(&self, plan: &StandPlan, places: &[Place]) -> Option<String> {
        let planned = |id: u32| plan.points.iter().any(|p| p.id == id);
        let left = plan.points.iter().map(|p| p.id);
        let left: Vec<_> = left
            .filter(|id| !self.points.iter().any(|p| p.point.id == *id))
            .map(|id| id.to_string())
            .collect();
        if !left.is_empty() {
            return Some(format!(
                "`points` says nothing about {}: every point of the plan needs a verdict",
                left.join(", ")
            ));
        }
        self.points.iter().find_map(|p| {
            let id = p.point.id;
            if planned(id) == (p.verdict == Fits::Added) {
                return Some(match planned(id) {
                    true => format!("the point {id} is of the plan, so it is not `added`"),
                    false => format!("the plan has no point {id}: a new one is `added`"),
                });
            }
            let known = places.iter().any(|place| place.repo == p.repo);
            (p.verdict == Fits::Differs && !known).then(|| {
                let repos: Vec<_> = places.iter().map(|p| p.repo.as_str()).collect();
                format!(
                    "the point {id} names the repository `{}`, and the task changes only: {}",
                    p.repo,
                    repos.join(", ")
                )
            })
        })
    }

    /// Notes what the plan expected where that is not so any more.
    pub fn compare(&mut self, plan: &StandPlan) {
        for p in &mut self.points {
            let old = plan.points.iter().find(|old| old.id == p.point.id);
            let old = old.filter(|old| old.expected.trim() != p.point.expected.trim());
            p.was = old.map(|old| old.expected.clone()).unwrap_or_default();
        }
    }

    /// Where the code contradicts the solution.
    pub fn findings(&self) -> Vec<Finding> {
        let differs = self.points.iter().filter(|p| p.verdict == Fits::Differs);
        differs
            .map(|p| Finding {
                id: 0,
                repo: p.repo.clone(),
                file: p.file.clone(),
                line: p.line,
                end_line: p.line,
                severity: Severity::Major,
                title: p.point.check.clone(),
                body: format!("Expected: {}\n\n{}", p.point.expected.trim(), p.note.trim()),
                fix: String::new(),
                checked: true,
                stand: Stand::Open,
                must_fix: false,
                point: Some(p.point.id),
            })
            .collect()
    }

    pub fn markdown(&self) -> String {
        let points = self.points.iter().map(|p| {
            let differs = p.verdict == Fits::Differs;
            (&p.point, if differs { p.note.trim() } else { "" })
        });
        markdown(&self.prepare, &self.unknown, points)
    }
}

impl StandPlan {
    pub fn markdown(&self) -> String {
        let points = self.points.iter().map(|p| (p, ""));
        let text = markdown(&self.prepare, &self.unknown, points);
        let parts = [self.text.trim(), text.as_str()];
        let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join("\n\n")
    }
}

/// Every point has a number of its own and says what is tried and expected.
fn whole<'a>(points: impl Iterator<Item = &'a mut StandPoint>) -> Result<(), String> {
    let mut seen = HashSet::new();
    for point in points {
        let id = point.id;
        if id == 0 {
            return Err("`points`: each one needs an `id`, a number from 1".into());
        }
        if !seen.insert(id) {
            return Err(format!("`points`: the id {id} is used twice"));
        }
        point.check = point.check.trim().into();
        point.steps.retain(|s| !s.trim().is_empty());
        for (name, text) in [("check", &point.check), ("expected", &point.expected)] {
            if text.trim().is_empty() {
                return Err(format!("`points`: the point {id} has no `{name}`"));
            }
        }
    }
    Ok(())
}

/// Each point with how the code differs, if it does.
fn markdown<'a>(
    prepare: &str,
    unknown: &[String],
    points: impl Iterator<Item = (&'a StandPoint, &'a str)>,
) -> String {
    let mut parts = Vec::new();
    if !prepare.trim().is_empty() {
        parts.push(format!("## Before you start\n\n{}", prepare.trim()));
    }
    if !unknown.is_empty() {
        let unknown: Vec<_> = unknown.iter().map(|u| item("-", u)).collect();
        parts.push(format!("## To be found out\n\n{}", unknown.join("\n")));
    }
    for (point, differs) in points {
        // A heading is one line.
        let check: Vec<_> = point.check.split_whitespace().collect();
        parts.push(format!("## {}. {}", point.id, check.join(" ")));
        if !point.why.trim().is_empty() {
            parts.push(point.why.trim().into());
        }
        let steps = point.steps.iter().zip(1..);
        let steps: Vec<_> = steps.map(|(s, n)| item(&format!("{n}."), s)).collect();
        if !steps.is_empty() {
            parts.push(steps.join("\n"));
        }
        parts.push(format!("**Expected:** {}", point.expected.trim()));
        if !differs.is_empty() {
            parts.push(format!("**The code differs:** {differs}"));
        }
    }
    parts.join("\n\n")
}

/// Its later lines, as those of a request, stay inside it.
fn item(mark: &str, text: &str) -> String {
    let inside = " ".repeat(mark.len() + 1);
    let lines: Vec<_> = text.trim().lines().collect();
    format!("{mark} {}", lines.join(&format!("\n{inside}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(id: u32) -> StandPoint {
        StandPoint {
            id,
            check: format!("Check {id}"),
            steps: vec!["Send it".into()],
            expected: "200".into(),
            why: String::new(),
        }
    }

    fn in_code(id: u32, verdict: Fits) -> PointInCode {
        PointInCode {
            point: point(id),
            verdict,
            note: "It gives 500".into(),
            was: String::new(),
            repo: "api".into(),
            file: "a.go".into(),
            line: 7,
        }
    }

    fn plan(ids: &[u32]) -> StandPlan {
        StandPlan {
            points: ids.iter().map(|id| point(*id)).collect(),
            ..StandPlan::default()
        }
    }

    fn check(points: Vec<PointInCode>) -> StandCheck {
        StandCheck {
            points,
            ..StandCheck::default()
        }
    }

    fn places() -> Vec<Place> {
        vec![Place {
            repo: "api".into(),
            path: "/w/api".into(),
            start: "abc".into(),
        }]
    }

    #[test]
    fn a_plan_needs_whole_points_or_a_reason() {
        assert!(plan(&[1, 3]).read().is_ok());
        assert!(plan(&[]).read().unwrap_err().contains("`text`"));
        let nothing = StandPlan {
            text: "Only a comment".into(),
            ..plan(&[])
        };
        assert!(nothing.read().is_ok());
        assert!(plan(&[0]).read().unwrap_err().contains("`id`"));
        assert!(plan(&[2, 2]).read().unwrap_err().contains("twice"));
        let mut no_end = plan(&[1]);
        no_end.points[0].expected = " ".into();
        assert!(no_end.read().unwrap_err().contains("`expected`"));
        // How to do it may not be known before the code.
        let mut no_steps = plan(&[1]);
        no_steps.points[0].steps = vec![" ".into()];
        assert_eq!(no_steps.read().unwrap().points[0].steps, [""; 0]);
    }

    #[test]
    fn a_check_says_how_and_where() {
        let with = |change: fn(&mut PointInCode)| {
            let mut p = in_code(1, Fits::Differs);
            change(&mut p);
            check(vec![p]).read()
        };
        assert!(with(|_| {}).is_ok());
        let e = with(|p| p.point.steps.clear()).unwrap_err();
        assert!(e.contains("`steps`"), "{e}");
        assert!(with(|p| p.note.clear()).unwrap_err().contains("`note`"));
        assert!(with(|p| p.file.clear()).unwrap_err().contains("`file`"));
        let holds = with(|p| {
            p.verdict = Fits::Holds;
            p.note.clear();
            p.file.clear();
            p.was = "made up".into();
        });
        assert_eq!(holds.unwrap().points[0].was, "");
    }

    #[test]
    fn every_point_of_the_plan_has_a_verdict() {
        let fault = |points: Vec<PointInCode>| {
            let fault = check(points).fault(&plan(&[1, 2]), &places());
            fault.unwrap_or_default()
        };
        let holds = |id| in_code(id, Fits::Holds);
        assert_eq!(fault(vec![holds(1), holds(2)]), "");
        assert_eq!(fault(vec![holds(1), holds(2), in_code(3, Fits::Added)]), "");
        assert!(fault(vec![holds(1)]).contains("nothing about 2"));
        assert!(fault(vec![holds(1), holds(2), holds(3)]).contains("no point 3"));
        let e = fault(vec![holds(1), in_code(2, Fits::Added)]);
        assert!(e.contains("not `added`"), "{e}");
        let mut stray = in_code(2, Fits::Differs);
        stray.repo = "web".into();
        assert!(fault(vec![holds(1), stray]).contains("`web`"));
    }

    #[test]
    fn what_was_expected_before_is_kept() {
        let mut changed = in_code(1, Fits::Changed);
        changed.point.expected = "201".into();
        let mut check = check(vec![changed, in_code(2, Fits::Holds)]);
        check.compare(&plan(&[1, 2]));
        assert_eq!((&*check.points[0].was, &*check.points[1].was), ("200", ""));
    }

    #[test]
    fn only_what_differs_is_a_finding() {
        let found = check(vec![
            in_code(1, Fits::Changed),
            in_code(2, Fits::Differs),
            in_code(3, Fits::Added),
        ])
        .findings();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].point, found[0].line), (Some(2), 7));
        assert!(found[0].is_grave());
        assert!(found[0].body.contains("Expected: 200") && found[0].body.contains("500"));
    }

    #[test]
    fn the_text_keeps_requests_inside_their_step() {
        let mut check = check(vec![in_code(1, Fits::Differs), in_code(2, Fits::Changed)]);
        check.prepare = "Apply the migration".into();
        check.unknown = vec!["The address".into()];
        check.points[0].point.steps = vec!["Send:\n```\nGET /a\n```".into(), "Look".into()];
        assert_eq!(
            check.markdown(),
            "## Before you start\n\nApply the migration\n\n\
             ## To be found out\n\n- The address\n\n\
             ## 1. Check 1\n\n1. Send:\n   ```\n   GET /a\n   ```\n2. Look\n\n\
             **Expected:** 200\n\n**The code differs:** It gives 500\n\n\
             ## 2. Check 2\n\n1. Send it\n\n**Expected:** 200"
        );
        let nothing = StandPlan {
            text: "Nothing to see".into(),
            ..plan(&[])
        };
        assert_eq!(nothing.markdown(), "Nothing to see");
    }
}
