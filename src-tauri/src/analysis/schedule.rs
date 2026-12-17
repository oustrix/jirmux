//! Run triggers: pure decisions about when a task should be (re)analysed.

use sha2::{Digest, Sha256};

use super::store::{AnalysisState, Status};

// Consumed by the runner (Task 7).
#[allow(dead_code)]
pub fn task_hash(summary: &str, description: &str) -> String {
    let mut h = Sha256::new();
    h.update(summary.as_bytes());
    h.update(b"\n\0\n");
    h.update(description.as_bytes());
    format!("{:x}", h.finalize())
}

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Seen {
    Nothing,
    Enqueue,
    NeedHash,
}

fn active(s: &AnalysisState) -> bool {
    matches!(s.status, Status::Queued | Status::Running)
}

#[allow(dead_code)]
pub fn on_board(state: Option<&AnalysisState>, status_category: &str, updated: &str) -> Seen {
    let Some(st) = state else {
        return if status_category == "done" {
            Seen::Nothing
        } else {
            Seen::Enqueue
        };
    };
    if active(st) || st.seen_updated.as_deref() == Some(updated) {
        Seen::Nothing
    } else {
        Seen::NeedHash
    }
}

/// Only mutates the state; the caller saves it and then asks `due`.
#[allow(dead_code)]
pub fn on_hash(
    state: &mut AnalysisState,
    status_category: &str,
    updated: &str,
    hash: &str,
    now: i64,
) {
    state.seen_updated = Some(updated.to_string());
    if state.task_hash.as_deref() == Some(hash) {
        state.outdated = false;
        state.pending_hash = None;
        state.pending_since = None;
    } else if status_category == "new" {
        if state.pending_hash.as_deref() != Some(hash) {
            state.pending_hash = Some(hash.to_string());
            state.pending_since = Some(now);
        }
    } else {
        state.outdated = true;
        state.pending_hash = None;
        state.pending_since = None;
    }
}

#[allow(dead_code)]
pub fn due(state: &AnalysisState, now: i64, debounce_min: u64) -> bool {
    let Some(since) = state.pending_since else {
        return false;
    };
    !active(state) && since.saturating_add((debounce_min as i64).saturating_mul(60)) <= now
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(status: Status) -> AnalysisState {
        AnalysisState {
            key: "K-1".into(),
            status,
            task_hash: Some("old".into()),
            seen_updated: Some("u1".into()),
            ..Default::default()
        }
    }

    #[test]
    fn new_task_enqueued_unless_done() {
        assert_eq!(on_board(None, "new", "u"), Seen::Enqueue);
        assert_eq!(on_board(None, "indeterminate", "u"), Seen::Enqueue);
        assert_eq!(on_board(None, "done", "u"), Seen::Nothing);
    }

    #[test]
    fn running_task_ignored() {
        for s in [Status::Queued, Status::Running] {
            assert_eq!(on_board(Some(&st(s)), "new", "u2"), Seen::Nothing);
        }
    }

    #[test]
    fn same_updated_is_nothing() {
        assert_eq!(
            on_board(Some(&st(Status::Done)), "new", "u1"),
            Seen::Nothing
        );
        assert_eq!(
            on_board(Some(&st(Status::Done)), "new", "u2"),
            Seen::NeedHash
        );
    }

    #[test]
    fn changed_hash_in_todo_starts_debounce() {
        let mut s = st(Status::Done);
        on_hash(&mut s, "new", "u2", "new-hash", 1000);
        assert_eq!(s.seen_updated.as_deref(), Some("u2"));
        assert_eq!(s.pending_hash.as_deref(), Some("new-hash"));
        assert_eq!(s.pending_since, Some(1000));
        assert!(!s.outdated);
    }

    #[test]
    fn second_change_restarts_debounce() {
        let mut s = st(Status::Done);
        on_hash(&mut s, "new", "u2", "h2", 1000);
        on_hash(&mut s, "new", "u3", "h2", 1500);
        assert_eq!(s.pending_since, Some(1000));
        on_hash(&mut s, "new", "u4", "h3", 2000);
        assert_eq!(s.pending_hash.as_deref(), Some("h3"));
        assert_eq!(s.pending_since, Some(2000));
    }

    #[test]
    fn change_back_to_analysed_hash_clears_pending() {
        let mut s = st(Status::Done);
        on_hash(&mut s, "new", "u2", "h2", 1000);
        on_hash(&mut s, "new", "u3", "old", 1100);
        assert_eq!(s.pending_hash, None);
        assert_eq!(s.pending_since, None);
    }

    #[test]
    fn change_back_to_analysed_hash_clears_outdated() {
        let mut s = st(Status::Done);
        s.outdated = true;
        on_hash(&mut s, "indeterminate", "u2", "old", 1000);
        assert!(!s.outdated);
        assert_eq!(s.pending_hash, None);
        assert_eq!(s.pending_since, None);
    }

    #[test]
    fn changed_hash_in_progress_marks_outdated() {
        let mut s = st(Status::Done);
        on_hash(&mut s, "indeterminate", "u2", "h2", 1000);
        assert!(s.outdated);
        assert_eq!(s.pending_hash, None);
        assert_eq!(s.pending_since, None);
    }

    #[test]
    fn due_after_ten_minutes() {
        let mut s = st(Status::Done);
        s.pending_since = Some(1000);
        assert!(!due(&s, 1000 + 599, 10));
        assert!(due(&s, 1000 + 600, 10));
        s.status = Status::Queued;
        assert!(!due(&s, 5000, 10));
        s.status = Status::Done;
        s.pending_since = None;
        assert!(!due(&s, 5000, 10));
    }

    #[test]
    fn hash_differs_on_description() {
        assert_ne!(task_hash("a", "b"), task_hash("a", "c"));
        assert_ne!(task_hash("a", "b"), task_hash("a\n\0\nb", ""));
        assert_eq!(task_hash("a", "b"), task_hash("a", "b"));
        assert_eq!(task_hash("a", "b").len(), 64);
    }
}
