import type { Draft } from "../api";

export interface PullDraft extends Draft {
  /** Reviewers the user does not want, by name. */
  without: string[];
}

/** A new pull request before it is created: everything can be changed. */
export default function PullForm({
  draft: d,
  busy,
  waiting,
  onChange,
  onCancel,
  onCreate,
}: {
  draft: PullDraft;
  busy: boolean;
  /** Bitbucket is being asked: there may be one already. */
  waiting: boolean;
  onChange: (draft: PullDraft) => void;
  onCancel: () => void;
  onCreate: () => void;
}) {
  return (
    <form
      className="pulls-form"
      // A swipe over the text must not take the page away.
      data-no-swipe
      onSubmit={(e) => {
        e.preventDefault();
        onCreate();
      }}
    >
      <input
        aria-label="Title"
        value={d.title}
        maxLength={255}
        disabled={busy}
        onChange={(e) => onChange({ ...d, title: e.target.value })}
      />
      <textarea
        aria-label="Description"
        value={d.description}
        disabled={busy}
        onChange={(e) => onChange({ ...d, description: e.target.value })}
      />
      <div className="pulls-line">
        {d.reviewers_error !== null ? (
          <span className="pulls-warn">
            Default reviewers are not known: {d.reviewers_error}
          </span>
        ) : d.reviewers.length === 0 ? (
          <span className="muted">No default reviewers</span>
        ) : (
          <span className="muted">Reviewers</span>
        )}
        {d.reviewers.map((r) => (
          <label key={r.name}>
            <input
              type="checkbox"
              checked={!d.without.includes(r.name)}
              disabled={busy}
              onChange={(e) =>
                onChange({
                  ...d,
                  without: e.target.checked
                    ? d.without.filter((n) => n !== r.name)
                    : [...d.without, r.name],
                })
              }
            />
            {r.display_name}
          </label>
        ))}
        <span className="review-space" />
        <button type="button" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
        <button
          type="submit"
          className="primary"
          disabled={busy || waiting || d.title.trim() === ""}
        >
          {busy ? "Creating…" : "Create"}
        </button>
      </div>
    </form>
  );
}
