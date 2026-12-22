//! The lines an edit changes: Claude Code's `structuredPatch` once the edit is
//! done, the call's own arguments before that.

use super::feed::str_of;
use serde::Serialize;
use serde_json::Value;
use ts_rs::TS;

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Hunk {
    /// First lines in the old and the new file; unknown while the hunk comes
    /// from the call's arguments.
    pub old_start: Option<u32>,
    pub new_start: Option<u32>,
    /// Each starts with ` `, `-` or `+`; `\` marks a note such as
    /// "No newline at end of file".
    pub lines: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct Diff {
    pub hunks: Vec<Hunk>,
    /// Lines were left out: the diff is too large.
    pub cut: bool,
}

fn prefixed(mark: char, lines: &[&str]) -> impl Iterator<Item = String> {
    lines.iter().map(move |l| format!("{mark}{l}"))
}

/// One hunk from two texts: the common ends are context.
fn hunk(old: &str, new: &str) -> Hunk {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let lines = prefixed(' ', &a[..head])
        .chain(prefixed('-', &a[head..a.len() - tail]))
        .chain(prefixed('+', &b[head..b.len() - tail]))
        .chain(prefixed(' ', &a[a.len() - tail..]))
        .collect();
    Hunk {
        old_start: None,
        new_start: None,
        lines,
    }
}

/// Every line added, where the lines start is not known.
fn all_added(content: &str) -> Hunk {
    Hunk {
        old_start: None,
        new_start: None,
        lines: prefixed('+', &content.lines().collect::<Vec<_>>()).collect(),
    }
}

impl Diff {
    fn of(hunks: Vec<Hunk>) -> Diff {
        Diff { hunks, cut: false }
    }

    /// A new file.
    pub fn created(content: &str) -> Diff {
        Diff::of(vec![Hunk {
            old_start: Some(0),
            new_start: Some(1),
            ..all_added(content)
        }])
    }

    /// What an `Edit`, `MultiEdit` or `Write` call asks for; `None` for other
    /// tools.
    pub fn from_call(tool: &str, input: &Value) -> Option<Diff> {
        fn text<'a>(v: &'a Value, k: &str) -> &'a str {
            str_of(v, k).unwrap_or("")
        }
        match tool {
            "Write" => Some(Diff::of(vec![all_added(text(input, "content"))])),
            "Edit" | "MultiEdit" => {
                let parts = input.get("edits").and_then(Value::as_array);
                let hunks = parts
                    .into_iter()
                    .flatten()
                    .chain([input])
                    .filter(|e| e.get("old_string").is_some() || e.get("new_string").is_some())
                    .map(|e| hunk(text(e, "old_string"), text(e, "new_string")))
                    .collect();
                Some(Diff::of(hunks))
            }
            _ => None,
        }
    }

    /// What the edit did, from its tool result; `None` when the result does
    /// not say.
    pub fn from_result(result: &Value) -> Option<Diff> {
        if str_of(result, "type") == Some("create") {
            return Some(Diff::created(str_of(result, "content")?));
        }
        let patch = result.get("structuredPatch")?.as_array()?;
        let num = |h: &Value, k: &str| h.get(k).and_then(Value::as_u64).map(|n| n as u32);
        let hunks: Vec<Hunk> = patch
            .iter()
            .map(|h| Hunk {
                old_start: num(h, "oldStart"),
                new_start: num(h, "newStart"),
                lines: h
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str().map(String::from))
                    .collect(),
            })
            .collect();
        // A Write that changed nothing gets an empty patch; an Edit did change
        // the file, so an empty patch there only means it could not be shown.
        let rewrite = str_of(result, "type") == Some("update");
        (rewrite || !hunks.is_empty()).then(|| Diff::of(hunks))
    }

    /// Lines (added, removed).
    pub fn counts(&self) -> (u32, u32) {
        let lines = self.hunks.iter().flat_map(|h| &h.lines);
        lines.fold((0, 0), |(a, r), l| match l.chars().next() {
            Some('+') => (a + 1, r),
            Some('-') => (a, r + 1),
            _ => (a, r),
        })
    }

    /// Keeps at most `max` bytes of lines, a newline counted after each.
    pub fn cut(mut self, max: usize) -> Diff {
        let mut used = 0;
        for (i, h) in self.hunks.iter_mut().enumerate() {
            let over = h.lines.iter().position(|l| {
                used += l.len() + 1;
                used > max
            });
            if let Some(keep) = over {
                h.lines.truncate(keep);
                self.hunks.truncate(if keep == 0 { i } else { i + 1 });
                self.cut = true;
                break;
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines(d: &Diff) -> Vec<Vec<&str>> {
        d.hunks
            .iter()
            .map(|h| h.lines.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn an_edit_call_keeps_its_common_ends_as_context() {
        let d = Diff::from_call(
            "Edit",
            &json!({"old_string":"a\nb\nc","new_string":"a\nx\ny\nc"}),
        )
        .unwrap();
        assert_eq!(lines(&d), [[" a", "-b", "+x", "+y", " c"]]);
        assert_eq!((d.hunks[0].old_start, d.hunks[0].new_start), (None, None));
        assert_eq!(d.counts(), (2, 1));
    }

    #[test]
    fn a_multi_edit_call_has_a_hunk_per_edit() {
        let d = Diff::from_call(
            "MultiEdit",
            &json!({"edits":[{"old_string":"a","new_string":"b"},{"old_string":"c","new_string":""}]}),
        )
        .unwrap();
        assert_eq!(lines(&d), [vec!["-a", "+b"], vec!["-c"]]);
    }

    #[test]
    fn a_write_call_adds_every_line() {
        let d = Diff::from_call("Write", &json!({"content":"1\n2\n"})).unwrap();
        assert_eq!(lines(&d), [["+1", "+2"]]);
        assert_eq!(d.hunks[0].new_start, None);
        assert_eq!(Diff::from_call("Bash", &json!({"command":"ls"})), None);
    }

    #[test]
    fn a_result_gives_the_patch_with_line_numbers() {
        let d = Diff::from_result(&json!({"structuredPatch":[
            {"oldStart":5,"oldLines":3,"newStart":6,"newLines":3,"lines":[" a","-b","+B"," c"]},
            {"oldStart":40,"newStart":41,"lines":["-z","\\ No newline at end of file"]}
        ]}))
        .unwrap();
        assert_eq!(d.hunks[0].old_start, Some(5));
        assert_eq!(d.hunks[1].new_start, Some(41));
        assert_eq!(d.counts(), (1, 2));
    }

    #[test]
    fn a_created_file_is_all_added_and_an_empty_patch_changes_nothing() {
        let d = Diff::from_result(&json!({"type":"create","content":"x\ny","structuredPatch":[]}))
            .unwrap();
        assert_eq!(lines(&d), [["+x", "+y"]]);
        assert_eq!(
            (d.hunks[0].old_start, d.hunks[0].new_start),
            (Some(0), Some(1))
        );
        let same = Diff::from_result(&json!({"type":"update","structuredPatch":[]})).unwrap();
        assert_eq!((same.hunks.len(), same.counts()), (0, (0, 0)));
        assert_eq!(Diff::from_result(&json!({"structuredPatch":[]})), None);
        assert_eq!(Diff::from_result(&json!("ok")), None);
    }

    #[test]
    fn cut_keeps_whole_lines_within_the_limit() {
        let d = Diff {
            hunks: vec![
                Hunk {
                    old_start: Some(1),
                    new_start: Some(1),
                    lines: vec!["+aaa".into(), "+bbb".into()],
                },
                Hunk {
                    old_start: Some(9),
                    new_start: Some(9),
                    lines: vec!["+ccc".into(), "+ddd".into()],
                },
            ],
            cut: false,
        };
        assert_eq!(d.clone().cut(1000), d);
        let cut = d.clone().cut(12);
        assert!(cut.cut);
        assert_eq!(lines(&cut), [vec!["+aaa", "+bbb"]]);
        let cut = d.cut(15);
        assert_eq!(lines(&cut), [vec!["+aaa", "+bbb"], vec!["+ccc"]]);
    }
}
