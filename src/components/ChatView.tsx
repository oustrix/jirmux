import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  type ChatError,
  type ChatState,
  type Elsewhere,
  type Issue,
  openChatInRex,
  refreshClaudeInfo,
  retryChat,
  sendChatMessage,
  sendHeldMessages,
  setChatMode,
  setChatModel,
  stopChat,
  unqueueChatMessage,
} from "../api";
import { toApiError } from "../errors";
import { hhmm } from "../time";
import { useChat } from "../useChat";
import { useClaudeInfo } from "../useClaudeInfo";
import { useWatched } from "../useWatched";
import ChatFeed from "./ChatFeed";
import ChatStatus from "./ChatStatus";
import Composer from "./Composer";
import ErrorBanner from "./ErrorBanner";

const STATES: Record<ChatState, string> = {
  not_running: "Not running",
  working: "Working",
  needs_you: "Needs you",
  finished: "Finished",
  failed: "Failed",
};

/** Closer to the end than this counts as being there. */
const NEAR_END_PX = 40;

/** Until then a chat just opened in Rex may be missing from the poll. */
const REX_START_MS = 15_000;

function errorText(e: ChatError): string {
  switch (e.code) {
    case "auth":
      return "Claude Code is not logged in. Run claude in a terminal and log in.";
    case "limit": {
      if (e.resets_at === null) return "Usage limit reached.";
      return `Usage limit reached. It resets at ${hhmm(new Date(e.resets_at * 1000))}.`;
    }
    case "died":
      return `Claude Code stopped: ${e.message}`;
    default:
      return e.message;
  }
}

interface Props {
  id: string;
  issue: Issue;
  title: string;
  /** The chat is open in another process. */
  elsewhere?: Elsewhere;
}

/** An open chat. Mounted per chat: the parent gives it `key={id}`. */
export default function ChatView({ id, issue, title, ...props }: Props) {
  const { chat, error, reload, showEarlier } = useChat(id);
  const claude = useClaudeInfo();
  useWatched(id);
  const [failure, setFailure] = useState<string | null>(null);
  // Just opened in Rex from here.
  const [launched, setLaunched] = useState(false);
  const [launching, setLaunching] = useState(false);
  useEffect(() => {
    if (!launched) return;
    const t = setTimeout(() => setLaunched(false), REX_START_MS);
    return () => clearTimeout(t);
  }, [launched]);
  const elsewhere = props.elsewhere ?? (launched ? "rex" : undefined);
  // The user agreed to write here although the chat is open elsewhere. Not
  // kept: nobody watches whether it was closed there while this is unmounted.
  const [agreed, setAgreed] = useState(false);
  // The backend found it open elsewhere before the poll did.
  const [refused, setRefused] = useState<string | null>(null);
  const [askingRex, setAskingRex] = useState(false);

  const wasElsewhere = useRef(elsewhere);
  useEffect(() => {
    if (wasElsewhere.current && !elsewhere) {
      setAgreed(false);
      setRefused(null);
    }
    wasElsewhere.current = elsewhere;
  }, [elsewhere]);

  const feed = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const [away, setAway] = useState(false);
  const shown = useRef<{ first?: string; height: number }>({ height: 0 });
  const items = chat?.items;
  // biome-ignore lint/correctness/useExhaustiveDependencies: runs after every change of the feed
  useLayoutEffect(() => {
    const el = feed.current;
    if (!el) return;
    const first = items?.[0]?.id;
    if (atEnd.current) el.scrollTop = el.scrollHeight;
    // Earlier items were put above: stay at the same place.
    else if (first !== shown.current.first)
      el.scrollTop += el.scrollHeight - shown.current.height;
    shown.current = { first, height: el.scrollHeight };
  }, [items, chat?.meta.state]);

  if (!chat) {
    return error ? (
      <div className="tab-pad">
        <ErrorBanner message={error} />
        <button type="button" onClick={reload}>
          Retry
        </button>
      </div>
    ) : (
      <div className="tab-pad muted">Loading…</div>
    );
  }

  const { meta } = chat;
  const running = meta.state !== "not_running";
  const blocked = !agreed && Boolean(elsewhere || refused);
  const place = elsewhere === "other" ? "elsewhere" : "in Rex";

  const run = async (fn: () => Promise<unknown>): Promise<boolean> => {
    setFailure(null);
    try {
      await fn();
      return true;
    } catch (e) {
      const err = toApiError(e);
      if (err.code === "open_elsewhere") {
        setAgreed(false);
        setRefused(err.message);
      } else setFailure(err.message);
      return false;
    }
  };
  const openInRex = async (anyway: boolean) => {
    setAskingRex(false);
    setLaunching(true);
    if (await run(() => openChatInRex(id, issue, anyway))) {
      setAgreed(false);
      setLaunched(true);
    }
    setLaunching(false);
  };
  const toEnd = () => {
    const el = feed.current;
    if (el) el.scrollTop = el.scrollHeight;
  };

  return (
    <div className="chat">
      <div className="chat-head">
        <span className="chat-title">{title}</span>
        <span className="chat-state">
          <span className={`chat-dot ${meta.state}`} />
          {STATES[meta.state]}
        </span>
        <button
          type="button"
          disabled={launching || chat.items.length === 0 || !chat.writable}
          onClick={() =>
            running || elsewhere ? setAskingRex(true) : void openInRex(false)
          }
        >
          Open in Rex
        </button>
      </div>
      <div className="chat-scroll">
        <div
          className="chat-feed"
          ref={feed}
          onScroll={(e) => {
            const el = e.currentTarget;
            atEnd.current =
              el.scrollHeight - el.scrollTop - el.clientHeight < NEAR_END_PX;
            setAway(!atEnd.current);
          }}
        >
          {chat.from > 0 && (
            <button type="button" onClick={showEarlier}>
              Show earlier
            </button>
          )}
          <ChatFeed chatId={id} items={chat.items} state={meta.state} />
        </div>
        {away && (
          <button type="button" className="chat-down" onClick={toEnd}>
            {meta.state === "needs_you" ? "↓ Claude needs you" : "↓"}
          </button>
        )}
      </div>
      <div className="chat-notes">
        {failure && (
          <ErrorBanner message={failure} onDismiss={() => setFailure(null)} />
        )}
        {error && <ErrorBanner message={error} />}
        {meta.error && (
          <div className="chat-note bad" role="alert">
            <span>{errorText(meta.error)}</span>
            <button
              type="button"
              onClick={() => void run(() => retryChat(id, agreed))}
            >
              Try again
            </button>
          </div>
        )}
        {!chat.writable && (
          <div className="chat-note">
            <span>The chat's folder has been deleted.</span>
          </div>
        )}
        {askingRex && (
          <div className="chat-note">
            <span>
              {running
                ? "The chat runs here. Opening it in Rex stops it."
                : `This chat is already open ${place}.`}
            </span>
            <button type="button" onClick={() => setAskingRex(false)}>
              Cancel
            </button>
            <button type="button" onClick={() => void openInRex(true)}>
              {running ? "Stop here and open in Rex" : "Open once more"}
            </button>
          </div>
        )}
        {blocked && (
          <div className="chat-note">
            <span>
              <b>{elsewhere ? `This chat is open ${place}.` : `${refused}.`}</b>
              <br />
              <span className="muted">
                Two places writing to one chat can mix up its history.
              </span>
            </span>
            <button type="button" onClick={() => setAgreed(true)}>
              Continue here anyway
            </button>
          </div>
        )}
      </div>
      <Composer
        chatId={id}
        meta={meta}
        disabled={blocked || !chat.writable}
        autoFocus={chat.items.length === 0}
        onSend={(text) => {
          atEnd.current = true;
          return run(() => sendChatMessage(id, issue, text, agreed));
        }}
        onTakeBack={(message) => run(() => unqueueChatMessage(id, message))}
        onSendHeld={() => {
          atEnd.current = true;
          return run(() => sendHeldMessages(id, issue, agreed));
        }}
        onStop={() => void run(() => stopChat(id))}
        onMode={(mode) => void run(() => setChatMode(id, mode))}
        info={claude.info}
        infoError={claude.error}
        // The known list is still good when this fails.
        onSlash={() => void refreshClaudeInfo().catch(() => {})}
        onModel={(choice) => void run(() => setChatModel(id, choice))}
      />
      <ChatStatus context={meta.context} limits={claude.info?.limits} />
    </div>
  );
}
