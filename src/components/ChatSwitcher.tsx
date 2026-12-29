import {
  createContext,
  type KeyboardEvent as ReactKeyboardEvent,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import type { ActiveChat, Issue, PipelineSummary } from "../api";
import { chatLabel, titleOf, URGENCY } from "../chats";
import { callingState, factoryLine, pipelineLine, spent } from "../pipeline";
import { usePopup } from "../usePopup";

interface Switch {
  /** The most urgent first. */
  chats: ActiveChat[];
  open: (chat: ActiveChat) => void;
  pipelines: PipelineSummary[];
  openPipeline: (issue: Issue) => void;
}

/** Given by `App`: every page's header has the switcher. */
export const ChatSwitch = createContext<Switch>({
  chats: [],
  open: () => {},
  pipelines: [],
  openPipeline: () => {},
});

/** "12m" for a step at work that is not silent, else what a card says. */
function pipelineNote(p: PipelineSummary): string {
  if (p.state === "working" && p.since !== null)
    return spent(Math.max(0, Date.now() / 1000 - p.since));
  return callingState(p) === p.state ? pipelineLine(p) : factoryLine(p);
}

/** The active chats and the pipelines of all tasks: how many wait and work, and
 * a menu (Cmd+J) to go to one. */
export default function ChatSwitcher() {
  const {
    chats,
    open: openChat,
    pipelines,
    openPipeline,
  } = useContext(ChatSwitch);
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

  // One that is at rest calls nobody, like a chat that is not listed.
  const listed = pipelines.filter((p) => p.state !== "not_running");
  // Its pipeline's row tells what a working agent does.
  const shown = chats.filter(
    (c) =>
      !(
        c.agent &&
        c.state === "working" &&
        listed.some((p) => p.issue.key === c.issue.key)
      ),
  );
  // Stable: of one state, pipelines stay before chats.
  const rows = [
    ...listed.map((p) => ({
      id: `pipeline:${p.issue.key}`,
      state: callingState(p),
      title: p.step,
      note: pipelineNote(p),
      issue: p.issue,
      go: () => openPipeline(p.issue),
    })),
    ...shown.map((c) => ({
      id: c.id,
      state: c.state,
      title: titleOf(c),
      note: chatLabel(c.state, c.asks),
      issue: c.issue,
      go: () => openChat(c),
    })),
  ].sort((a, b) => URGENCY[a.state] - URGENCY[b.state]);

  const working = rows.filter((r) => r.state === "working").length;
  // One that holds no work is listed, and calls nobody.
  const resting = rows.filter((r) => r.state === "not_running").length;
  const waiting = rows.length - working - resting;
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
            <span className={`chat-dot ${rows[0].state}`} />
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
          {rows.length === 0 && <p className="muted">No active chats</p>}
          {rows.map((r) => (
            <button
              type="button"
              key={r.id}
              onClick={() => {
                setOpen(false);
                r.go();
              }}
            >
              <div className="chat-switch-title">
                <span className={`chat-dot ${r.state}`} />
                <span>{r.title}</span>
                <small>{r.note}</small>
              </div>
              <div className="chat-switch-task">
                {r.issue.key} · {r.issue.summary}
              </div>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
