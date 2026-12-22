import { useRef, useState } from "react";
import type { ChatMeta, ClaudeInfo, ModelChoice } from "../api";
import { useKept } from "../useKept";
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
  onStop: () => void;
  onMode: (mode: string) => void;
  info: ClaudeInfo | null;
  infoError: string | null;
  onModel: (choice: Partial<ModelChoice>) => void;
}

export default function Composer({
  chatId,
  meta,
  disabled,
  autoFocus,
  onSend,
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
  const busy = meta.state === "working" || meta.state === "needs_you";
  const canSend = !busy && !sending && !disabled && text.trim() !== "";

  const send = async () => {
    if (!canSend || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    if (await onSend(text)) setText("");
    inFlight.current = false;
    setSending(false);
  };

  return (
    <div className="composer">
      <textarea
        aria-label="Message"
        placeholder="Message…"
        autoFocus={autoFocus}
        disabled={disabled}
        readOnly={sending}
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
  );
}
