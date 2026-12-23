import { useEffect, useRef } from "react";
import { type Comment, type Place, placeText } from "../review";

/** The comments of the open file, and what can be done with them. */
export interface FileReview {
  comments: Comment[];
  draft: Comment | null;
  /** The comment to scroll to, by id. */
  goTo: string | null;
  onArrived: () => void;
  onEdit: (c: Comment) => void;
  onDelete: (c: Comment) => void;
  onType: (text: string) => void;
  onSave: () => void;
  onCancel: () => void;
}

interface Props {
  comment: Comment;
  place: Place;
  gone: boolean;
  review: FileReview;
}

/** A comment under its lines, or its editor. */
export default function ReviewNote({ comment, place, gone, review }: Props) {
  const { draft, goTo, onArrived } = review;
  const box = useRef<HTMLElement>(null);
  const editing = draft?.id === comment.id;
  const wanted = goTo === comment.id;
  useEffect(() => {
    if (!wanted) return;
    box.current?.scrollIntoView?.({ block: "nearest" });
    const text = box.current?.querySelector("textarea");
    text?.focus({ preventScroll: true });
    text?.setSelectionRange(text.value.length, text.value.length);
    onArrived();
  }, [wanted, onArrived]);

  const where = gone
    ? "These lines are gone, or not shown here"
    : placeText(place);
  const saved = review.comments.find((c) => c.id === comment.id)?.text ?? "";
  return (
    <article
      className={`note-box ${gone ? "gone" : ""}`}
      ref={box}
      aria-label={`Comment, ${where}`}
    >
      {gone && (
        <pre>
          {comment.lines[0].text.trim()}
          {comment.lines.length > 1 && " …"}
        </pre>
      )}
      {editing ? (
        <textarea
          aria-label="Comment"
          placeholder="Comment…"
          value={draft.text}
          onChange={(e) => review.onType(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Escape") {
              // Never leaves the task, nor drops what is written.
              e.preventDefault();
              if ([saved, ""].includes(draft.text.trim())) review.onCancel();
            } else if (e.key === "Enter" && e.metaKey) {
              e.preventDefault();
              if (draft.text.trim()) review.onSave();
            }
          }}
        />
      ) : (
        <div className="note-text">{comment.text}</div>
      )}
      <footer>
        <span>{where}</span>
        {editing ? (
          <>
            <span className="note-keys">⌘↩</span>
            <button type="button" onClick={review.onCancel}>
              Cancel
            </button>
            <button
              type="button"
              className="primary"
              disabled={!draft.text.trim()}
              onClick={review.onSave}
            >
              Save
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="link"
              onClick={() => review.onEdit(comment)}
            >
              Edit
            </button>
            <button
              type="button"
              className="link"
              onClick={() => review.onDelete(comment)}
            >
              Delete
            </button>
          </>
        )}
      </footer>
    </article>
  );
}
