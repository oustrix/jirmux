//! Run triggers: pure decisions about when a task should be (re)analysed.

use sha2::{Digest, Sha256};

use super::store::{AnalysisState, Status};

pub fn task_hash(summary: &str, description: &str) -> String {
    let mut h = Sha256::new();
    h.update(summary.as_bytes());
    h.update(b"\n\0\n");
    h.update(description.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Seen {
    Nothing,
    Enqueue,
    NeedHash,
}

/// The user's Cancel: nothing but a manual run starts the task again.
fn user_cancelled(s: &AnalysisState) -> bool {
    s.status == Status::Cancelled && s.cancelled_by_user
}

/// A run that ended without ever producing a result, for a reason other
/// than the user's Cancel: it failed, or its task left the board.
pub fn retryable(s: &AnalysisState) -> bool {
    s.task_hash.is_none()
        && match s.status {
            Status::Failed => true,
            Status::Cancelled => !s.cancelled_by_user,
            _ => false,
        }
}

/// `first_since_start`: the first board after the app started that has
/// this task; a retryable task gets one more try then.
pub fn on_board(
    state: Option<&AnalysisState>,
    status_category: &str,
    updated: &str,
    first_since_start: bool,
) -> Seen {
    let Some(st) = state else {
        return if status_category == "done" {
            Seen::Nothing
        } else {
            Seen::Enqueue
        };
    };
    let changed = st.seen_updated.as_deref() != Some(updated);
    if st.is_active() {
        Seen::Nothing
    } else if retryable(st) && status_category != "done" && (changed || first_since_start) {
        Seen::Enqueue
    } else if changed {
        Seen::NeedHash
    } else {
        Seen::Nothing
    }
}

/// Only mutates the state; the caller saves it and then asks `due`.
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
        return;
    }
    // The stored result no longer matches the task; without one there is
    // nothing to be out of date.
    state.outdated = state.task_hash.is_some();
    if status_category == "new" && !user_cancelled(state) {
        if state.pending_hash.as_deref() != Some(hash) {
            state.pending_hash = Some(hash.to_string());
            state.pending_since = Some(now);
        }
    } else {
        // Not re-run on its own: in progress, or cancelled by the user.
        state.pending_hash = None;
        state.pending_since = None;
    }
}

pub fn due(state: &AnalysisState, now: i64, debounce_min: u64) -> bool {
    let Some(since) = state.pending_since else {
        return false;
    };
    !state.is_active()
        && !user_cancelled(state)
        && since.saturating_add((debounce_min as i64).saturating_mul(60)) <= now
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
        assert_eq!(on_board(None, "new", "u", false), Seen::Enqueue);
        assert_eq!(on_board(None, "indeterminate", "u", false), Seen::Enqueue);
        assert_eq!(on_board(None, "done", "u", false), Seen::Nothing);
    }

    #[test]
    fn running_task_ignored() {
        for s in [Status::Queued, Status::Running] {
            assert_eq!(on_board(Some(&st(s)), "new", "u2", true), Seen::Nothing);
        }
    }

    #[test]
    fn same_updated_is_nothing() {
        assert_eq!(
            on_board(Some(&st(Status::Done)), "new", "u1", true),
            Seen::Nothing
        );
        assert_eq!(
            on_board(Some(&st(Status::Done)), "new", "u2", false),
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
        // The result no longer matches the task, until the debounced run.
        assert!(s.outdated);
        // The user's Cancel stops the run, not the mark.
        s.status = Status::Cancelled;
        s.cancelled_by_user = true;
        on_hash(&mut s, "new", "u3", "new-hash", 1100);
        assert!(s.outdated);
        assert_eq!(s.pending_since, None);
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

    fn no_result(status: Status) -> AnalysisState {
        AnalysisState {
            task_hash: None,
            ..st(status)
        }
    }

    #[test]
    fn failed_without_result_retried_on_change_or_first_board() {
        let s = no_result(Status::Failed);
        assert_eq!(
            on_board(Some(&s), "indeterminate", "u2", false),
            Seen::Enqueue
        );
        assert_eq!(on_board(Some(&s), "new", "u1", true), Seen::Enqueue);
        // Same board again: no retry loop.
        assert_eq!(on_board(Some(&s), "new", "u1", false), Seen::Nothing);
        // A done task is not analysed.
        assert_eq!(on_board(Some(&s), "done", "u1", true), Seen::Nothing);
        assert_eq!(on_board(Some(&s), "done", "u2", false), Seen::NeedHash);
    }

    #[test]
    fn only_board_cancels_are_retried() {
        let mut s = no_result(Status::Cancelled);
        assert!(retryable(&s));
        assert_eq!(on_board(Some(&s), "new", "u2", false), Seen::Enqueue);
        s.cancelled_by_user = true;
        assert!(!retryable(&s));
        assert_eq!(on_board(Some(&s), "new", "u1", true), Seen::Nothing);
        assert_eq!(on_board(Some(&s), "new", "u2", false), Seen::NeedHash);
    }

    #[test]
    fn failed_rerun_with_result_not_retried() {
        let s = st(Status::Failed);
        assert!(!retryable(&s));
        assert_eq!(on_board(Some(&s), "new", "u1", true), Seen::Nothing);
        for status in [Status::Done, Status::Queued, Status::Running] {
            assert!(!retryable(&no_result(status)));
        }
    }

    #[test]
    fn never_analysed_is_not_outdated() {
        let mut s = no_result(Status::Cancelled);
        s.cancelled_by_user = true;
        on_hash(&mut s, "indeterminate", "u2", "h2", 1000);
        assert!(!s.outdated);
        assert_eq!(s.seen_updated.as_deref(), Some("u2"));
    }

    #[test]
    fn user_cancel_waits_for_a_manual_run() {
        let by_board = |hash: Option<&str>| AnalysisState {
            task_hash: hash.map(String::from),
            ..st(Status::Cancelled)
        };
        let by_user = |hash| AnalysisState {
            cancelled_by_user: true,
            ..by_board(hash)
        };
        // A To Do edit starts the debounce only after the board's cancel.
        for hash in [None, Some("old")] {
            let mut s = by_board(hash);
            on_hash(&mut s, "new", "u2", "h2", 1000);
            assert_eq!(s.pending_since, Some(1000), "{hash:?}");
            assert!(due(&s, 1600, 10), "{hash:?}");

            let mut s = by_user(hash);
            on_hash(&mut s, "new", "u2", "h2", 1000);
            assert_eq!(s.seen_updated.as_deref(), Some("u2"));
            assert_eq!((s.pending_hash, s.pending_since), (None, None), "{hash:?}");
            // An earlier result is only out of date.
            assert_eq!(s.outdated, hash.is_some(), "{hash:?}");
        }
        // A debounce started before the user's Cancel never comes due.
        let mut s = by_user(None);
        s.pending_hash = Some("h2".into());
        s.pending_since = Some(1000);
        assert!(!due(&s, 5000, 10));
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

    /// The hash is stored on disk: a changed format would mark every task as changed.
    #[test]
    fn hash_is_lowercase_hex_sha256() {
        assert_eq!(
            task_hash("a", "b"),
            "024b377cb47b5a04b275ad6a6a11cedf387265de5c543777ea0a4f2dc5841925"
        );
    }

    #[test]
    fn hash_differs_on_description() {
        assert_ne!(task_hash("a", "b"), task_hash("a", "c"));
        assert_ne!(task_hash("a", "b"), task_hash("a\n\0\nb", ""));
        assert_eq!(task_hash("a", "b"), task_hash("a", "b"));
        assert_eq!(task_hash("a", "b").len(), 64);
    }
}
