pub mod agent;
pub mod context;
pub mod prompt;
pub mod render;
pub mod runner;
pub mod schedule;
pub mod store;

/// Extra system prompt for a new session: points the agent at the task
/// analysis file. `None` when there is no analysis yet.
pub fn analysis_note(store: &store::Store, key: &str) -> Option<String> {
    if !store.has_result(key) {
        return None;
    }
    let mut note = format!(
        "Before starting, read the task analysis at {}. It was made on the branches and commits listed in its header; treat file:line as approximate when your branch differs.",
        store.result_path(key).display()
    );
    if store.load(key).is_some_and(|s| s.outdated) {
        note.push_str(" The task changed after the analysis; it may be out of date.");
    }
    Some(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{AnalysisState, Store};

    #[test]
    fn analysis_note_none_without_result() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(analysis_note(&Store::new(t.path().into()), "K-1"), None);
    }

    #[test]
    fn analysis_note_mentions_outdated() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().into());
        store.write_result("K-1", "# x").unwrap();
        let n = analysis_note(&store, "K-1").unwrap();
        assert!(n.contains(&format!("{}", store.result_path("K-1").display())));
        assert!(!n.contains("may be out of date"));
        let st = AnalysisState {
            key: "K-1".into(),
            outdated: true,
            ..Default::default()
        };
        store.save(&st).unwrap();
        assert!(
            analysis_note(&store, "K-1")
                .unwrap()
                .contains("may be out of date")
        );
    }
}
