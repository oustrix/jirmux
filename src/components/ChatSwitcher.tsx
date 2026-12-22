import {
  createContext,
  type KeyboardEvent as ReactKeyboardEvent,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import type { ActiveChat } from "../api";
import { chatLabel } from "../chats";
import { usePopup } from "../usePopup";

interface Switch {
  /** The most urgent first. */
  chats: ActiveChat[];
  open: (chat: ActiveChat) => void;
}

/** Given by `App`: every page's header has the switcher. */
export const ChatSwitch = createContext<Switch>({ chats: [], open: () => {} });

/** The active chats of all tasks: how many wait and work, and a menu (Cmd+J)
 * to go to one. */
export default function ChatSwitcher() {
  const { chats, open: openChat } = useContext(ChatSwitch);
  const [open, setOpen] = useState(false);
  const { root, button } = usePopup(open, () => setOpen(false));
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (!e.metaKey || e.shiftKey || e.altKey || e.ctrlKey) return;
      if (e.code !== "KeyJ") return;
      // Other pages stay mounted, each with its own switcher.
      if (root.current?.closest("[inert]")) return;
      if (document.querySelector("dialog[open]")) return;
      e.preventDefault();
      setOpen((o) => !o);
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [root]);
  useEffect(() => {
    if (open) list.current?.querySelector("button")?.focus();
  }, [open]);

  const move = (e: ReactKeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const rows = [...(list.current?.querySelectorAll("button") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    rows[(at + step + rows.length) % rows.length]?.focus();
  };

  const working = chats.filter((c) => c.state === "working").length;
  const waiting = chats.length - working;
  return (
    <div className="chat-switch" ref={root}>
      <button
        type="button"
        ref={button}
        aria-expanded={open}
        title="Active chats (⌘J)"
        onClick={() => setOpen(!open)}
      >
        {waiting > 0 && (
          <span title="Waiting for you">
            <span className={`chat-dot ${chats[0].state}`} />
            {waiting}
          </span>
        )}
        {working > 0 && (
          <span title="Working">
            <span className="chat-dot working" />
            {working}
          </span>
        )}
        Chats ▾
      </button>
      {open && (
        // biome-ignore lint/a11y/noStaticElementInteractions: the arrows move between the buttons inside
        <div className="chat-switch-pop" ref={list} onKeyDown={move}>
          {chats.length === 0 && <p className="muted">No active chats</p>}
          {chats.map((c) => (
            <button
              type="button"
              key={c.id}
              onClick={() => {
                setOpen(false);
                openChat(c);
              }}
            >
              <div className="chat-switch-title">
                <span className={`chat-dot ${c.state}`} />
                <span>{c.title ?? "New chat"}</span>
                <small>{chatLabel(c.state, c.asks)}</small>
              </div>
              <div className="chat-switch-task">
                {c.issue.key} · {c.issue.summary}
              </div>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
