import { useEffect, useRef } from "react";
import { plural } from "../plural";

interface Props {
  busy: number;
  /** What the user agrees to. */
  action: "Quit" | "Restart";
  onConfirm: () => void;
  onCancel: () => void;
}

/** Asked before chats at work are interrupted, or unsent messages lost. */
export default function QuitDialog({
  busy,
  action,
  onConfirm,
  onCancel,
}: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className="quit-dialog"
      onCancel={(e) => {
        e.preventDefault();
        onCancel();
      }}
      // Escape is for the dialog, not for the page under it.
      onKeyDown={(e) => e.stopPropagation()}
    >
      <p>
        <b>{plural(busy, "chat")} not finished.</b>
      </p>
      <p className="muted">
        Claude will be interrupted, and messages it has not read will be lost.
        You can go on with a message later.
      </p>
      <div className="actions">
        <button type="button" onClick={onCancel}>
          Keep working
        </button>
        <button type="button" className="danger" onClick={onConfirm}>
          {action} anyway
        </button>
      </div>
    </dialog>
  );
}
