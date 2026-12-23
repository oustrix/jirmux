import { type KeyboardEvent, useId, useRef, useState } from "react";
import type { ChatMeta, ClaudeInfo, CommandInfo, ModelChoice } from "../api";
import { atWork } from "../chats";
import { findCommands, namesOf, slashQuery } from "../slash";
import { useKept } from "../useKept";
import MessageQueue from "./MessageQueue";
import ModelMenu from "./ModelMenu";
import SlashList, { optionId } from "./SlashList";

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
  /** A command is about to be typed: newer ones are wanted. */
  onSlash: () => void;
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
  onSlash,
  onModel,
}: Props) {
  const [text, setText] = useKept(`draft/${chatId}`, "");
  const [sending, setSending] = useState(false);
  // State alone would let a second Enter through before the next render.
  const inFlight = useRef(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const busy = atWork(meta.state);
  const canSend = !sending && !disabled && text.trim() !== "";

  const listId = useId();
  // Typing opens the list of commands; Escape, sending and leaving the message
  // close it.
  const [listing, setListing] = useState(false);
  // By name: the list may be replaced by a newer one while it is open.
  const [chosenName, setChosenName] = useState<string | null>(null);
  const query = listing && !disabled ? slashQuery(text) : null;
  const found = query === null ? [] : findCommands(info?.commands ?? [], query);
  const chosen = found.find((c) => c.name === chosenName) ?? found[0];

  const type = (next: string) => {
    if (slashQuery(next) !== null && query === null) onSlash();
    setText(next);
    setListing(true);
    setChosenName(null);
  };
  const pick = (c: CommandInfo) => {
    setText(`/${c.name} `);
    setListing(false);
  };
  /** Whether the key was for the list. */
  const listKey = (e: KeyboardEvent): boolean => {
    if (!chosen || query === null) return false;
    const move = (by: number) => {
      const at = found.indexOf(chosen) + by + found.length;
      setChosenName(found[at % found.length].name);
    };
    switch (e.key) {
      case "ArrowDown":
        move(1);
        return true;
      case "ArrowUp":
        move(-1);
        return true;
      case "Escape":
        setListing(false);
        return true;
      case "Enter":
        // Typed in full: there is nothing to complete.
        if (e.shiftKey || namesOf(chosen).includes(query)) return false;
        pick(chosen);
        return true;
      case "Tab":
        if (e.shiftKey) return false;
        pick(chosen);
        return true;
      default:
        return false;
    }
  };

  const send = async () => {
    if (!canSend || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    // Now, not once it is sent: until then this may be another composer, or
    // hold the next message.
    setText("");
    setListing(false);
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
        {chosen && (
          <SlashList
            id={listId}
            commands={found}
            chosen={chosen}
            onPick={pick}
          />
        )}
        <textarea
          ref={box}
          aria-label="Message"
          placeholder="Message…"
          autoFocus={autoFocus}
          disabled={disabled}
          value={text}
          aria-autocomplete="list"
          aria-controls={chosen && listId}
          aria-activedescendant={chosen && optionId(listId, chosen)}
          onChange={(e) => type(e.target.value)}
          onBlur={() => setListing(false)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (listKey(e)) {
              e.preventDefault();
              return;
            }
            if (e.key !== "Enter" || e.shiftKey) return;
            e.preventDefault();
            void send();
          }}
        />
        <div className="composer-bar">
          {meta.read_only ? (
            <span className="muted">Read only</span>
          ) : (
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
          )}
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
