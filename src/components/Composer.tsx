import {
  type KeyboardEvent,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type { ChatMeta, ClaudeInfo, CommandInfo, ModelChoice } from "../api";
import { atWork } from "../chats";
import { findCommands, namesOf, slashQuery } from "../slash";
import { useHoldSpace } from "../useHoldSpace";
import { useKept } from "../useKept";
import { useVoice } from "../useVoice";
import { insertSaid, minutes } from "../voice";
import MessageQueue from "./MessageQueue";
import ModelMenu from "./ModelMenu";
import SlashList, { optionId } from "./SlashList";
import VoiceNote from "./VoiceNote";

const MODES = [
  ["auto", "Auto"],
  ["manual", "Manual"],
  ["acceptEdits", "Accept edits"],
  ["plan", "Plan"],
] as const;

interface Props {
  chatId: string;
  issueKey: string;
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
  issueKey,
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

  // Where the selection goes once the text that voice typing sets is shown.
  const select = useRef<[number, number] | null>(null);
  useLayoutEffect(() => {
    if (!select.current) return;
    box.current?.setSelectionRange(...select.current);
    select.current = null;
  });
  const put = (next: string, from: number, to: number) => {
    select.current = [from, to];
    setText(next);
    setListing(false);
  };
  const voice = useVoice(issueKey, (said) => {
    const el = box.current;
    if (!el) return;
    const next = insertSaid(el.value, el.selectionStart, el.selectionEnd, said);
    put(next.text, next.caret, next.caret);
  });
  const speaking = voice.state !== "idle";
  const space = useHoldSpace(box, speaking, {
    restore: put,
    start: () => void voice.start(),
    stop: () => void voice.stop(),
    cancel: voice.cancel,
  });
  const canSend = !sending && !disabled && !speaking && text.trim() !== "";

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
      {voice.problem && (
        <div className="chat-notes">
          <VoiceNote problem={voice.problem} onDismiss={voice.dismiss} />
        </div>
      )}
      <div className="composer" data-no-swipe={speaking ? "" : undefined}>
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
          onBlur={() => {
            setListing(false);
            space.onBlur();
          }}
          onKeyUp={space.onKeyUp}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || space.onKeyDown(e)) return;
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
          {speaking && (
            <span className="voice-state" role="status">
              {voice.state === "recording" && (
                <>
                  <span className="voice-dot" /> {minutes(voice.seconds)}
                </>
              )}
              {voice.state === "starting" && "Starting…"}
              {voice.state === "recognising" && "Recognising…"}
            </span>
          )}
          {speaking && (
            <button type="button" onClick={voice.cancel}>
              Cancel
            </button>
          )}
          <button
            type="button"
            className="voice-button"
            aria-label={
              voice.state === "recording" ? "Stop recording" : "Voice typing"
            }
            aria-pressed={voice.state === "recording"}
            title="Hold Space to speak, or click to start and stop"
            disabled={
              disabled ||
              voice.state === "starting" ||
              voice.state === "recognising"
            }
            // The caret stays in the message.
            onMouseDown={(e) => e.preventDefault()}
            onClick={() =>
              void (voice.state === "recording" ? voice.stop() : voice.start())
            }
          >
            <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
              <rect x="5.5" y="1" width="5" height="8.5" rx="2.5" />
              <path d="M3 7.5a5 5 0 0 0 10 0M8 12.5V15" />
            </svg>
          </button>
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
