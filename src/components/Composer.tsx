import { useRef, useState } from "react";
import type { ChatMeta, ClaudeInfo, ModelChoice } from "../api";
import { useKept } from "../useKept";
import MessageQueue from "./MessageQueue";
import ModelMenu from "./ModelMenu";

const MODES = [
  ["auto", "Auto"],
  ["manual", "Manual"],
  ["acceptEdits", "Accept edits"],
  ["plan", "Plan"],
] as const;

interface Props {
  chatId: string;
  meta: ChatMeta;
  /** Nothing can be written now. */
  disabled: boolean;
  autoFocus: boolean;
  /** Resolves to whether the message was taken. */
  onSend: (text: string) => Promise<boolean>;
  /** Resolves to whether Claude had not read the message yet. */
  onTakeBack: (messageId: string) => Promise<boolean>;
  onSendHeld: () => Promise<unknown>;
  onStop: () => void;
  onMode: (mode: string) => void;
  info: ClaudeInfo | null;
  infoError: string | null;
  onModel: (choice: Partial<ModelChoice>) => void;
}

/** `first`, then what is already written. */
const before = (first: string) => (old: string) =>
  old.trim() === "" ? first : `${first}\n\n${old}`;

export default function Composer({
  chatId,
  meta,
  disabled,
  autoFocus,
  onSend,
  onTakeBack,
  onSendHeld,
  onStop,
  onMode,
  info,
  infoError,
  onModel,
}: Props) {
  const [text, setText] = useKept(`draft/${chatId}`, "");
  const [sending, setSending] = useState(false);
  // State alone would let a second Enter through before the next render.
  const inFlight = useRef(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const busy = meta.state === "working" || meta.state === "needs_you";
  const canSend = !sending && !disabled && text.trim() !== "";

  const send = async () => {
    if (!canSend || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    // Now, not once it is sent: until then this may be another composer, or
    // hold the next message.
    setText("");
    if (!(await onSend(text))) setText(before(text));
    inFlight.current = false;
    setSending(false);
  };

  return (
    <>
      <MessageQueue
        queue={meta.queue}
        disabled={disabled}
        onTakeBack={onTakeBack}
        onEdit={(old) => {
          setText(before(old));
          box.current?.focus();
        }}
        onSendHeld={onSendHeld}
      />
      <div className="composer">
        <textarea
          ref={box}
          aria-label="Message"
          placeholder="Message…"
          autoFocus={autoFocus}
          disabled={disabled}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing)
              return;
            e.preventDefault();
            void send();
          }}
        />
        <div className="composer-bar">
          <select
            aria-label="Mode"
            value={meta.pending_mode ?? meta.mode}
            onChange={(e) => onMode(e.target.value)}
          >
            {MODES.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
          <ModelMenu
            current={meta.model}
            info={info}
            error={infoError}
            onPick={onModel}
          />
          {(meta.pending_mode || meta.model_pending) && (
            <span className="muted">after this turn</span>
          )}
          <span className="grow" />
          {busy && (
            <button type="button" onClick={onStop}>
              Stop
            </button>
          )}
          <button
            type="button"
            className="primary"
            disabled={!canSend}
            onClick={() => void send()}
          >
            Send
          </button>
        </div>
      </div>
    </>
  );
}
