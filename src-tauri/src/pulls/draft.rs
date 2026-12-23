//! What a new pull request says before the user changes it.

use super::{ask, count, origin_ref};
use crate::bitbucket::Reviewer;
use serde::Serialize;
use std::path::Path;
use ts_rs::TS;

const COMMITS_MAX: usize = 100;
/// Bitbucket takes no longer ones.
const TITLE_MAX: usize = 255;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Draft {
    pub title: String,
    pub description: String,
    pub reviewers: Vec<Reviewer>,
    /// Why the default reviewers are not known.
    pub reviewers_error: Option<String>,
}

/// Without reviewers. `task`: the key and the summary; `None` for a promotion,
/// which brings the changes of others too.
pub fn draft(
    repo: &Path,
    from: &str,
    to: &str,
    task: Option<(&str, &str)>,
) -> Result<Draft, String> {
    let (from_ref, to_ref) = (origin_ref(from), origin_ref(to));
    let range = ["--no-merges", &from_ref, "--not", &to_ref];
    let max = format!("--max-count={COMMITS_MAX}");
    let mut args = vec![
        "log",
        "--no-show-signature",
        "--no-color",
        "--format=%s",
        &max,
    ];
    args.extend(range);
    args.push("--");
    let log = ask(repo, &args)?;
    let subjects: Vec<&str> = log.lines().filter(|l| !l.is_empty()).collect();
    let mut lines: Vec<String> = subjects.iter().map(|s| format!("- {s}")).collect();
    let more = count(repo, &range)?.saturating_sub(COMMITS_MAX as u64);
    if more > 0 {
        lines.push(format!("- and {more} more"));
    }
    let title = match task {
        Some((key, summary)) => format!("{key} {summary}"),
        None => {
            let keys = task_keys(&log);
            if !keys.is_empty() {
                lines.splice(0..0, [keys.join(", "), String::new()]);
            }
            // As Bitbucket itself would name it.
            let mut name = from.chars();
            name.next()
                .map(|c| c.to_uppercase().chain(name).collect())
                .unwrap_or_default()
        }
    };
    let words: Vec<&str> = title.split_whitespace().collect();
    Ok(Draft {
        title: words.join(" ").chars().take(TITLE_MAX).collect(),
        description: lines.join("\n"),
        reviewers: Vec::new(),
        reviewers_error: None,
    })
}

/// Keys like `ABC-12` in a text, each once, in its order.
fn task_keys(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        let Some((project, number)) = word.split_once('-') else {
            continue;
        };
        let fits = project.len() > 1
            && project.starts_with(|c: char| c.is_ascii_uppercase())
            && project
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit());
        if fits && !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fx;
    use super::*;

    #[test]
    fn a_branch_and_a_promotion() {
        let f = Fx::new();
        f.elsewhere("test", "ABC-2 theirs");
        f.elsewhere("test", "fix(ABC-10): it, see UTF-8x and ABC-2");
        crate::testing::git(&f.repo, &["fetch", "-q"]);
        let d = draft(&f.repo, "test", "master", None).unwrap();
        assert_eq!(d.title, "Test");
        assert_eq!(
            d.description,
            "ABC-10, ABC-2\n\n- fix(ABC-10): it, see UTF-8x and ABC-2\n- ABC-2 theirs"
        );
        let d = draft(&f.repo, "test", "master", Some(("K-1", "Do\n it"))).unwrap();
        assert_eq!(d.title, "K-1 Do it");
        assert!(d.description.starts_with("- fix("));
        let long = "x".repeat(300);
        let d = draft(&f.repo, "test", "master", Some(("K-1", &long))).unwrap();
        assert_eq!(d.title.len(), TITLE_MAX);
        assert!(draft(&f.repo, "gone", "master", None).is_err());
    }
}
