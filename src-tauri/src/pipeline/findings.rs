//! What the reviews of a task and the checks of its plan for the stand have found, and what became of each finding. Pure.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::engine::Commits;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Severity {
    Critical,
    Major,
    Minor,
}

/// How a finding stands with the one who writes the code.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Stand {
    Open,
    /// Sent, and not answered yet.
    Sent,
    /// Called so; the next check tells.
    Fixed,
    Disputed {
        why: String,
        /// A later check has raised it again.
        insists: bool,
    },
    /// The user agrees with the reason.
    Agreed {
        why: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Finding {
    /// Given by the `Book`, through the whole run; 0 before that.
    pub id: u32,
    pub repo: String,
    pub file: String,
    pub line: u32,
    pub end_line: u32,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// What the reviewer suggests; may be empty.
    pub fix: String,
    /// Whether revmux could confirm it.
    pub checked: bool,
    pub stand: Stand,
    /// The user wants it done: it cannot be disputed any more.
    #[serde(default)]
    pub must_fix: bool,
    /// Of the plan for the stand, when the check of it has found this and no review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub point: Option<u32>,
}

/// Which check a finding is of. Each opens, drops and takes only its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finder {
    Review,
    Stand,
}

/// The review of one repository.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Report {
    pub repo: String,
    /// The commits it looked at; the same one twice: there was nothing to review.
    pub from: String,
    pub to: String,
    /// Empty once the `Book` has taken them.
    pub findings: Vec<Finding>,
    /// Older than the task, or of no weight: only shown.
    pub notes: Vec<Finding>,
    pub questions: Vec<String>,
    #[ts(type = "number")]
    pub tokens: u64,
}

/// Those of all reviews of a run, and of all checks of its plan for the stand: see
/// `Finder`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Book {
    pub findings: Vec<Finding>,
    pub last_id: u32,
    /// The commit each repository was reviewed at last.
    #[ts(skip)]
    pub reviewed: Commits,
    /// The next review is of all the code, not of what came since the last one.
    #[ts(skip)]
    pub whole: bool,
    #[ts(type = "number")]
    pub tokens: u64,
    /// Called fixed, and taken for it by the user, who went on without a check.
    #[serde(default)]
    #[ts(skip)]
    pub taken: Vec<u32>,
}

/// What the one who writes the code says to a finding.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct FindingAnswer {
    /// Its number.
    pub finding: u32,
    pub answer: Answered,
    #[serde(default)]
    pub why: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Answered {
    Fixed,
    Disputed,
}

impl Finding {
    /// Worth another round by itself.
    pub fn is_grave(&self) -> bool {
        self.severity != Severity::Minor
    }

    pub fn finder(&self) -> Finder {
        match self.point {
            None => Finder::Review,
            Some(_) => Finder::Stand,
        }
    }

    /// How one found again stands.
    fn stand_again(&self) -> Stand {
        match &self.stand {
            Stand::Disputed { why, .. } => Stand::Disputed {
                why: why.clone(),
                insists: true,
            },
            agreed @ Stand::Agreed { .. } => agreed.clone(),
            _ => Stand::Open,
        }
    }

    /// Whether it stays when the check that could find it again has not.
    fn outlives_check(&self) -> bool {
        match self.stand {
            // The next review looks only at what is new.
            Stand::Open => self.finder() == Finder::Review && !self.is_grave(),
            Stand::Sent | Stand::Fixed => false,
            Stand::Disputed { .. } | Stand::Agreed { .. } => true,
        }
    }

    /// "api.go:12"
    pub fn place(&self) -> String {
        match self.line {
            0 => self.file.clone(),
            line => format!("{}:{line}", self.file),
        }
    }
}

impl Book {
    /// The findings of a review, taken out of its reports. A repository without a
    /// report, or with nothing to review, has no new commits: what was called fixed
    /// there cannot be.
    pub fn take(&mut self, reports: &mut [Report]) {
        self.forget_taken(Finder::Review);
        for report in reports {
            self.tokens += report.tokens;
            if report.from == report.to {
                continue;
            }
            self.reviewed.insert(report.repo.clone(), report.to.clone());
            let mut named = Vec::new();
            for mut new in std::mem::take(&mut report.findings) {
                new.repo = report.repo.clone();
                let (id, title) = numbered(&new.title);
                let old = self.findings.iter().position(|f| {
                    f.finder() == Finder::Review
                        && Some(f.id) == id
                        && f.repo == report.repo
                        && !named.contains(&f.id)
                });
                if old.is_some() {
                    new.title = title.to_string();
                }
                named.push(self.put(old, new));
            }
            // The review stands in place of the one before it.
            self.findings.retain(|f| {
                f.finder() != Finder::Review
                    || f.repo != report.repo
                    || named.contains(&f.id)
                    || f.outlives_check()
            });
        }
        // Those left are of the other repositories.
        self.reopen(Finder::Review);
        self.findings.sort_by_key(|f| f.id);
    }

    /// The findings of a check of the plan for the stand, which looks at all
    /// repositories. A point is the same finding until the user has settled it: the
    /// agent brings such a point in line with the code, so what differs there later is
    /// something else. `same`: the commits are those of the last check, and the agent
    /// was not told what is settled.
    pub fn take_stand(&mut self, found: Vec<Finding>, same: bool) {
        self.forget_taken(Finder::Stand);
        let named: Vec<_> = found.iter().map(|f| f.point).collect();
        for new in found {
            let mut all = self.findings.iter();
            // The last one there is: those before it are settled.
            let old = all.rposition(|f| {
                let settled = matches!(f.stand, Stand::Agreed { .. });
                f.point.is_some() && f.point == new.point && (same || !settled)
            });
            self.put(old, new);
        }
        self.findings.retain(|f| {
            f.finder() != Finder::Stand || named.contains(&f.point) || f.outlives_check()
        });
    }

    /// In place of the one at `old`, which was found again, or as a new one. Its number.
    fn put(&mut self, old: Option<usize>, mut new: Finding) -> u32 {
        if let Some(old) = old.map(|at| &mut self.findings[at]) {
            (new.id, new.must_fix) = (old.id, old.must_fix);
            new.stand = old.stand_again();
            *old = new;
            return old.id;
        }
        self.last_id += 1;
        new.id = self.last_id;
        self.findings.push(new);
        self.last_id
    }

    /// They were about another plan, or another solution.
    pub fn forget_stand(&mut self) {
        self.findings.retain(|f| f.finder() != Finder::Stand);
    }

    fn forget_taken(&mut self, of: Finder) {
        let own = self.findings.iter().filter(|f| f.finder() == of);
        let own: Vec<_> = own.map(|f| f.id).collect();
        self.taken.retain(|id| !own.contains(id));
    }

    /// Those called fixed, or sent and never answered, are open again.
    pub fn reopen(&mut self, of: Finder) {
        for f in self.findings.iter_mut().filter(|f| f.finder() == of) {
            let fixed = f.stand == Stand::Fixed && !self.taken.contains(&f.id);
            if fixed || f.stand == Stand::Sent {
                f.stand = Stand::Open;
            }
        }
    }

    /// The user goes on without a check of what is called fixed.
    pub fn take_fixed(&mut self, of: Finder) {
        self.forget_taken(of);
        let own = self.findings.iter().filter(|f| f.finder() == of);
        let fixed = own.filter(|f| f.stand == Stand::Fixed);
        self.taken.extend(fixed.map(|f| f.id));
    }

    /// Those of `of` to send now, and those in `also`, the gravest first.
    pub fn send(&mut self, of: &[Finder], also: &[u32]) -> Vec<Finding> {
        let open = self.findings.iter_mut();
        let meant = |f: &Finding| of.contains(&f.finder()) || also.contains(&f.id);
        let open = open.filter(|f| f.stand == Stand::Open && meant(f));
        let mut sent: Vec<_> = open
            .map(|f| {
                f.stand = Stand::Sent;
                f.clone()
            })
            .collect();
        sent.sort_by_key(|f| f.severity);
        sent
    }

    /// Why the answers cannot be taken. The agent repeats its whole block now and
    /// then: what was answered before may stand there again.
    /// `own`: the repositories whose findings the agent was sent.
    pub fn fault(&self, answers: &[FindingAnswer], own: impl Fn(&str) -> bool) -> Option<String> {
        let of = |f: &Finding| answers.iter().find(|a| a.finding == f.id);
        let unanswered = |f: &&Finding| f.stand == Stand::Sent && own(&f.repo) && of(f).is_none();
        let left: Vec<_> = self.findings.iter().filter(unanswered).collect();
        if !left.is_empty() {
            let left: Vec<_> = left.iter().map(|f| format!("R{}", f.id)).collect();
            return Some(format!("`answers` says nothing about {}", left.join(", ")));
        }
        answers.iter().find_map(|a| {
            let id = a.finding;
            if id == 0 || id > self.last_id {
                return Some(format!("`answers`: there is no finding R{id}"));
            }
            // One that another agent answers now does not count, see `answer`.
            let found = self.findings.iter().find(|f| f.id == id);
            if a.answer == Answered::Fixed || found.is_some_and(|f| !own(&f.repo)) {
                return None;
            }
            if a.why.trim().is_empty() {
                return Some(format!("`answers`: R{id} is disputed without a `why`"));
            }
            let must = found.is_some_and(|f| f.must_fix);
            must.then(|| {
                format!(
                    "`answers`: the user wants R{id} fixed, it cannot be disputed again. If you cannot fix it, say so in plain text, without the block"
                )
            })
        })
    }

    /// What it says to those of other repositories does not count.
    pub fn answer(&mut self, answers: &[FindingAnswer], own: impl Fn(&str) -> bool) {
        for f in self.findings.iter_mut().filter(|f| own(&f.repo)) {
            let Some(a) = answers.iter().find(|a| a.finding == f.id) else {
                continue;
            };
            let insists = match f.stand {
                Stand::Sent | Stand::Fixed => false,
                Stand::Disputed { insists, .. } => insists,
                Stand::Open | Stand::Agreed { .. } => continue,
            };
            f.stand = match a.answer {
                Answered::Fixed => Stand::Fixed,
                Answered::Disputed => Stand::Disputed {
                    why: a.why.trim().to_string(),
                    insists,
                },
            };
        }
    }

    /// Those in `fix` have to be done and are open again; the user agrees with
    /// the reasons of the others.
    pub fn settle_disputes(&mut self, fix: &[u32]) -> Result<(), String> {
        if let Some(id) = fix.iter().find(|id| !self.disputes().any(|f| f.id == **id)) {
            return Err(format!("R{id} is not disputed"));
        }
        for f in &mut self.findings {
            let Stand::Disputed { why, .. } = &f.stand else {
                continue;
            };
            if fix.contains(&f.id) {
                f.must_fix = true;
                f.stand = Stand::Open;
            } else {
                f.stand = Stand::Agreed { why: why.clone() };
            }
        }
        Ok(())
    }

    pub fn open(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.stand == Stand::Open)
    }

    pub fn open_of(&self, of: Finder) -> impl Iterator<Item = &Finding> {
        self.open().filter(move |f| f.finder() == of)
    }

    pub fn disputes_of(&self, of: Finder) -> impl Iterator<Item = &Finding> {
        self.disputes().filter(move |f| f.finder() == of)
    }

    pub fn disputes(&self) -> impl Iterator<Item = &Finding> {
        let disputed = |f: &&Finding| matches!(f.stand, Stand::Disputed { .. });
        self.findings.iter().filter(disputed)
    }
}

/// "R3: Title", as a later review names an earlier finding. Only with a sign
/// after the number: "R2 bucket is public" is a title, and as the old finding it
/// could be one the user has settled.
fn numbered(title: &str) -> (Option<u32>, &str) {
    let read = || {
        let rest = title.trim_start().trim_start_matches(['[', '(']);
        let rest = rest.strip_prefix('R')?;
        let end = rest.find(|c: char| !c.is_ascii_digit())?;
        let after = rest[end..].trim_start_matches([']', ')']);
        let closed = after.len() < rest[end..].len();
        let title = after
            .trim_start()
            .trim_start_matches([':', '.', '-', '–', '—', '·']);
        let signed = title.len() < after.trim_start().len();
        let parted = closed || signed && title.starts_with(char::is_whitespace);
        let title = title.trim_start();
        (parted && !title.is_empty()).then_some((rest[..end].parse().ok()?, title))
    };
    read().map_or((None, title), |(id, title)| (Some(id), title))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn finding(severity: Severity, title: &str) -> Finding {
        Finding {
            id: 0,
            repo: String::new(),
            file: "a.go".into(),
            line: 12,
            end_line: 14,
            severity,
            title: title.into(),
            body: "It breaks".into(),
            fix: "Mend it".into(),
            checked: true,
            stand: Stand::Open,
            must_fix: false,
            point: None,
        }
    }

    pub fn report(repo: &str, to: &str, findings: Vec<Finding>) -> Report {
        Report {
            repo: repo.into(),
            from: "0".into(),
            to: to.into(),
            findings,
            tokens: 10,
            ..Report::default()
        }
    }

    fn answer(finding: u32, answer: Answered, why: &str) -> FindingAnswer {
        FindingAnswer {
            finding,
            answer,
            why: why.into(),
        }
    }

    use Answered::{Disputed, Fixed};
    use Severity::{Critical, Major, Minor};

    /// R1 and R2 of `api`, R3 of `web`.
    fn book() -> Book {
        let mut book = Book::default();
        let api = vec![finding(Minor, "One"), finding(Major, "Two")];
        let web = vec![finding(Critical, "Three")];
        book.take(&mut [report("api", "a", api), report("web", "a", web)]);
        book
    }

    fn all(book: &Book) -> Vec<(u32, &str, &Stand)> {
        let all = book.findings.iter();
        all.map(|f| (f.id, f.title.as_str(), &f.stand)).collect()
    }

    fn disputed(insists: bool) -> Stand {
        Stand::Disputed {
            why: "Wrong".into(),
            insists,
        }
    }

    #[test]
    fn they_are_numbered_through_the_run() {
        let mut book = book();
        let open = &Stand::Open;
        assert_eq!(
            all(&book),
            [(1, "One", open), (2, "Two", open), (3, "Three", open)]
        );
        assert_eq!(book.findings[2].repo, "web");
        assert_eq!(book.tokens, 20);
        assert_eq!(book.reviewed["web"], "a");

        book.send(&[Finder::Review], &[]);
        let findings = vec![
            finding(Major, "R2: Two still"),
            finding(Major, "R3: not of this repository"),
            finding(Major, "R2 — said twice"),
            finding(Major, "R2D2 is lost"),
        ];
        let mut reports = [report("api", "b", findings)];
        book.take(&mut reports);
        assert_eq!(reports[0].findings, []);
        // R1 was sent and is not named; R3 stands, as `web` was not looked at.
        assert_eq!(
            all(&book),
            [
                (2, "Two still", open),
                (3, "Three", open),
                (4, "R3: not of this repository", open),
                (5, "R2 — said twice", open),
                (6, "R2D2 is lost", open),
            ]
        );
    }

    #[test]
    fn a_number_is_read_in_the_ways_models_write_it() {
        for title in ["R7: Two", "[R7] Two", "R7 · Two", " (R7) - Two", "R7. Two"] {
            assert_eq!(numbered(title), (Some(7), "Two"), "{title}");
        }
        for title in [
            "R7",
            "R: Two",
            "Race: two",
            "R7x",
            "",
            // A store, a page, a prefix: taken for a number it could vanish.
            "R7 bucket is public",
            "R7.dev is public",
            "R7-based names",
        ] {
            assert_eq!(numbered(title), (None, title), "{title}");
        }
    }

    #[test]
    fn what_a_later_review_does_not_name() {
        let mut book = Book::default();
        let new = |n| (0..n).map(|_| finding(Minor, "x")).collect::<Vec<_>>();
        book.take(&mut [report("api", "a", new(5))]);
        book.findings[1].stand = Stand::Sent;
        book.findings[2].stand = Stand::Fixed;
        book.findings[3].stand = disputed(false);
        book.findings[4].stand = Stand::Agreed { why: "Yes".into() };
        let mut grave = finding(Major, "x");
        (grave.id, grave.repo) = (6, "api".into());
        book.findings.push(grave);
        book.last_id = 6;
        book.take(&mut [report("api", "b", vec![])]);
        let ids: Vec<_> = book.findings.iter().map(|f| f.id).collect();
        assert_eq!(ids, [1, 4, 5]);
    }

    #[test]
    fn without_new_commits_nothing_is_fixed() {
        let mut book = book();
        book.send(&[Finder::Review], &[]);
        let answers = [1, 2, 3].map(|id| answer(id, Fixed, ""));
        book.answer(&answers, |_| true);
        let mut nothing = report("web", "0", vec![]);
        nothing.tokens = 0;
        book.take(&mut [report("api", "b", vec![]), nothing]);
        assert_eq!(all(&book), [(3, "Three", &Stand::Open)]);
        assert_eq!(book.reviewed["web"], "a");
    }

    #[test]
    fn each_check_has_its_own_findings() {
        let at = |point| Finding {
            repo: "api".into(),
            point: Some(point),
            ..finding(Severity::Major, "Stand")
        };
        let mut book = book();
        let reviews = book.findings.len();
        book.take_stand(vec![at(4), at(7)], false);
        assert_eq!(book.open_of(Finder::Stand).count(), 2);
        assert_eq!(book.open_of(Finder::Review).count(), reviews);
        let ids: Vec<_> = book.open_of(Finder::Stand).map(|f| f.id).collect();
        assert_eq!(book.send(&[Finder::Stand], &[]).len(), 2);
        assert_eq!(book.open_of(Finder::Review).count(), reviews);
        // The other one does not open them, nor lets them go.
        book.reopen(Finder::Review);
        book.take(&mut [report("api", "z", vec![])]);
        assert_eq!(book.open_of(Finder::Stand).count(), 0);
        book.take_stand(vec![at(7)], false);
        let left: Vec<_> = book.open_of(Finder::Stand).map(|f| f.id).collect();
        assert_eq!(left, ids[1..]);
        book.forget_stand();
        assert!(book.findings.iter().all(|f| f.finder() == Finder::Review));
    }

    #[test]
    fn the_reviewer_insists() {
        let mut book = book();
        book.send(&[Finder::Review], &[]);
        book.answer(
            &[
                answer(1, Fixed, ""),
                answer(2, Disputed, " Wrong "),
                answer(3, Fixed, ""),
            ],
            |_| true,
        );
        assert_eq!(book.findings[1].stand, disputed(false));
        book.take(&mut [report("api", "b", vec![finding(Major, "R2: Two")])]);
        assert_eq!(book.findings[0].stand, disputed(true));
        assert_eq!(book.disputes().count(), 1);
        // The block is sent again as a whole.
        book.answer(&[answer(2, Disputed, "Wrong")], |_| true);
        assert_eq!(book.findings[0].stand, disputed(true));
        // What the user agreed with is over.
        book.settle_disputes(&[]).unwrap();
        book.take(&mut [report("api", "c", vec![finding(Major, "R2: Two")])]);
        let agreed = Stand::Agreed {
            why: "Wrong".into(),
        };
        assert_eq!(book.findings[0].stand, agreed);
        assert!(book.open().all(|f| f.repo == "web"));
    }

    #[test]
    fn the_gravest_are_sent_first() {
        let mut book = book();
        let sent: Vec<_> = book
            .send(&[Finder::Review], &[])
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(sent, [3, 2, 1]);
        assert_eq!(book.send(&[Finder::Review], &[]), []);
        assert_eq!(book.open().count(), 0);
        book.reopen(Finder::Review);
        assert_eq!(book.open().count(), 3);
    }

    #[test]
    fn every_finding_sent_is_answered() {
        let mut book = book();
        // Nothing was sent yet.
        assert_eq!(book.fault(&[], |_| true), None);
        book.send(&[Finder::Review], &[]);
        let fault = |book: &Book, answers: &[FindingAnswer]| {
            book.fault(answers, |_| true).unwrap_or_default()
        };
        let all = |a: Answered, why| [1, 2, 3].map(|id| answer(id, a, why));
        let e = fault(&book, &all(Fixed, "")[..1]);
        assert!(e.contains("R2, R3"), "{e}");
        let mut unknown = all(Fixed, "").to_vec();
        unknown.push(answer(4, Fixed, ""));
        assert!(fault(&book, &unknown).contains("no finding R4"));
        assert!(fault(&book, &all(Disputed, " ")).contains("without a `why`"));
        assert_eq!(book.fault(&all(Disputed, "No"), |_| true), None);
        book.answer(&all(Disputed, "No"), |_| true);
        // Those of another number are not touched.
        assert!(book.settle_disputes(&[1, 9]).unwrap_err().contains("R9"));
        assert_eq!(book.disputes().count(), 3);
        book.settle_disputes(&[2]).unwrap();
        assert_eq!(book.disputes().count(), 0);
        assert_eq!(book.send(&[Finder::Review], &[])[0].id, 2);
        assert!(fault(&book, &all(Disputed, "No")).contains("the user wants R2 fixed"));
        // Also when a later review raises it again.
        book.answer(&all(Fixed, ""), |_| true);
        book.take(&mut [report("api", "b", vec![finding(Major, "R2: Two")])]);
        book.send(&[Finder::Review], &[]);
        assert!(book.fault(&[answer(2, Disputed, "No")], |_| true).is_some());
        // One that is gone from the book is known.
        assert_eq!(
            book.fault(&[answer(1, Fixed, ""), answer(2, Fixed, "")], |_| true),
            None
        );
    }

    #[test]
    fn where_it_is() {
        let mut one = finding(Minor, "One");
        assert_eq!(one.place(), "a.go:12");
        one.line = 0;
        assert_eq!(one.place(), "a.go");
        assert!(!one.is_grave() && finding(Major, "Two").is_grave());
    }
}
