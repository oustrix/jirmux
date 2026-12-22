import { useState } from "react";
import type { QueuedMessage } from "../api";

interface Props {
  queue: QueuedMessage[];
  /** Nothing can be written now. */
  disabled: boolean;
  /** Resolves to whether the message was given back. */
  onTakeBack: (id: string) => Promise<boolean>;
  onEdit: (text: string) => void;
  onSendHeld: () => Promise<unknown>;
}

/** Messages Claude has not read yet: waiting for it, or for the user. */
export default function MessageQueue({
  queue,
  disabled,
  onTakeBack,
  onEdit,
  onSendHeld,
}: Props) {
  const [taking, setTaking] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const busy = taking !== null || sending;

  const takeBack = async (q: QueuedMessage, edit: boolean) => {
    setTaking(q.id);
    if ((await onTakeBack(q.id)) && edit) onEdit(q.text);
    setTaking(null);
  };
  const sendHeld = async () => {
    setSending(true);
    await onSendHeld();
    setSending(false);
  };

  const part = (title: string, held: boolean) => {
    const messages = queue.filter((q) => q.held === held);
    if (messages.length === 0) return null;
    return (
      <section className="chat-queue" aria-label={title}>
        <header>
          <span>{title}</span>
          {held && (
            <button
              type="button"
              disabled={disabled || busy}
              onClick={() => void sendHeld()}
            >
              {messages.length > 1 ? "Send all" : "Send"}
            </button>
          )}
        </header>
        <ul>
          {messages.map((q) => (
            <li key={q.id}>
              <span className="chat-queue-text" title={q.text}>
                {q.text}
              </span>
              <button
                type="button"
                disabled={busy}
                onClick={() => void takeBack(q, true)}
              >
                Edit
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void takeBack(q, false)}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      </section>
    );
  };

  return (
    <>
      {part("Not sent", true)}
      {part("Claude reads next", false)}
    </>
  );
}
