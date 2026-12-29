import {
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  continuePipeline,
  fileReady,
  type Inbox,
  type InboxRow,
  type Issue,
} from "../api";
import { titleOf } from "../chats";
import { spent } from "../pipeline";
import { taskKind } from "../taskKind";
import { useElsewhere } from "../useElsewhere";
import type { useUpdater } from "../useUpdater";
import { ChatSwitch } from "./ChatSwitcher";
import ChatView from "./ChatView";
import {
  PanelErrors,
  PanelLoading,
  StepPanel,
  usePipelinePanel,
} from "./PipelinePanel";
import type { JumpTo } from "./TaskView";
import TopBar, { type View } from "./TopBar";
import "./Inbox.css";

type OpenTask = (issue: Issue, to: JumpTo, chat: string | null) => void;

interface Props {
  inbox: Inbox;
  /** It is the page on screen: a chat that is mounted counts as watched, and
   * a pipeline as looked at. */
  active: boolean;
  title: string;
  error: string | null;
  lastOk: Date | null;
  updater: ReturnType<typeof useUpdater>;
  onView: (v: View) => void;
  onOpenTask: OpenTask;
}

/** What waits for the user in all tasks, and what is needed to deal with it. */
export default function InboxView(p: Props) {
  const { rows, working, queued } = p.inbox;
  const details = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const { active } = p;
  const [shown, setShown, over] = useShownRow(rows, active, details);

  useEffect(() => {
    if (!active) return;
    const h = (e: KeyboardEvent) => {
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (!step || e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
      if (document.querySelector("dialog[open]")) return;
      const at = e.target as Node;
      if (at !== document.body && !list.current?.contains(at)) return;
      const buttons = [...(list.current?.querySelectorAll("button") ?? [])];
      const now = buttons.findIndex((b) => b.ariaCurrent === "true");
      const next = buttons[now + step];
      if (!next) return;
      e.preventDefault();
      next.focus();
      next.click();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [active]);

  const now = Date.now() / 1000;
  return (
    <div className="board-root">
      <TopBar
        title={p.title}
        view="inbox"
        onView={p.onView}
        error={p.error}
        lastOk={p.lastOk}
        updater={p.updater}
      />
      <div className="inbox">
        <div className="inbox-list" ref={list}>
          {rows.length === 0 && <div className="muted">Nothing needs you</div>}
          {rows.map((r) => (
            <button
              type="button"
              key={r.issue.key}
              className={`kind-${taskKind(r.issue)}`}
              aria-current={r.issue.key === shown?.issue.key}
              onClick={() => setShown(r)}
            >
              <div className="inbox-key">
                <b>{r.issue.key}</b>
                {r.since !== null && (
                  <span>{spent(Math.max(0, now - r.since))}</span>
                )}
              </div>
              <div className="inbox-summary">{r.issue.summary}</div>
              <div className={`inbox-label ${r.kind}`}>{r.label}</div>
            </button>
          ))}
          <div className="muted">
            {working} at work, {queued} in the queue
          </div>
        </div>
        {active && shown ? (
          <div className="inbox-details tab-content" ref={details}>
            <Details
              // What is loaded, asked and written is of one thing.
              key={what(shown)}
              row={shown}
              over={over}
              onOpenTask={p.onOpenTask}
            />
          </div>
        ) : (
          <div className="inbox-empty" />
        )}
      </div>
    </div>
  );
}

/** What of a task is shown: the same for as long as its panel is. */
const what = ({ issue, kind, step, chat }: InboxRow) =>
  JSON.stringify([issue.key, chat ?? [kind, step]]);

const isField = (e: Element | null) =>
  e instanceof HTMLTextAreaElement ||
  (e instanceof HTMLInputElement && e.type === "text");

/** The row shown, how to choose another, and whether it is over. Once it is, the
 * next one is shown, but not while the user types in the details, nor before
 * a click there has done its work. A failed chat stays while the page is on
 * screen and the chat at rest: its row goes as soon as it is looked at. */
function useShownRow(
  rows: InboxRow[],
  active: boolean,
  details: { current: HTMLDivElement | null },
): [InboxRow | null, (row: InboxRow) => void, boolean] {
  const [shown, setShown] = useState<InboxRow | null>(rows[0] ?? null);
  const { chats } = useContext(ChatSwitch);
  // Where it was in the list.
  const place = useRef(0);
  const pressed = useRef(false);

  const follow = useCallback(() => {
    const at = document.activeElement;
    const typing = isField(at) && details.current?.contains(at);
    const next = () => rows[Math.min(place.current, rows.length - 1)] ?? null;
    setShown((old) => {
      if (!old) return next();
      const known = rows.find((r) => what(r) === what(old));
      if (known) return known;
      // Its failure was to be read, until the user has set it to work again.
      const again = chats.some(
        (c) => c.id === old.chat && c.state === "working",
      );
      if (old.failed && active && !again) return old;
      if (typing || pressed.current)
        return old.failed ? { ...old, failed: false } : old;
      return rows.find((r) => r.issue.key === old.issue.key) ?? next();
    });
  }, [rows, chats, active, details]);
  // Before the paint: a row that is gone is not shown for a moment.
  useLayoutEffect(follow, [follow]);
  useLayoutEffect(() => {
    const at = rows.findIndex((r) => r.issue.key === shown?.issue.key);
    if (at >= 0) place.current = at;
  }, [rows, shown]);

  useEffect(() => {
    // The focus has moved, and a click has been heard, only after the event.
    let later: ReturnType<typeof setTimeout>;
    const soon = () => {
      clearTimeout(later);
      later = setTimeout(follow);
    };
    const down = (e: PointerEvent) => {
      pressed.current = details.current?.contains(e.target as Node) ?? false;
    };
    const up = () => {
      pressed.current = false;
      soon();
    };
    document.addEventListener("focusout", soon);
    document.addEventListener("pointerdown", down);
    document.addEventListener("pointerup", up);
    document.addEventListener("pointercancel", up);
    return () => {
      clearTimeout(later);
      document.removeEventListener("focusout", soon);
      document.removeEventListener("pointerdown", down);
      document.removeEventListener("pointerup", up);
      document.removeEventListener("pointercancel", up);
    };
  }, [follow, details]);
  // The task may wait for something else first.
  const waits = rows.some((r) => r.issue.key === shown?.issue.key);
  return [shown, setShown, shown !== null && !shown.failed && !waits];
}

function Details({
  row,
  over,
  onOpenTask,
}: {
  row: InboxRow;
  over: boolean;
  onOpenTask: OpenTask;
}) {
  const { issue, chat, label, also } = row;
  return (
    <>
      <div className="inbox-head">
        <span className="muted">{issue.key}</span>
        <h2>{issue.summary}</h2>
        <button
          type="button"
          onClick={() => onOpenTask(issue, chat ? "chats" : "pipeline", chat)}
        >
          Open task
        </button>
        {chat && <p className="inbox-label">{label}</p>}
        {also.length > 0 && <p className="muted">Also: {also.join(", ")}</p>}
        {over && (
          <p className="muted" role="status">
            This does not wait for you any more
          </p>
        )}
      </div>
      {chat ? (
        <Chat id={chat} row={row} />
      ) : (
        <Step row={row} onOpenTask={onOpenTask} />
      )}
    </>
  );
}

function Chat({ id, row }: { id: string; row: InboxRow }) {
  const { chats } = useContext(ChatSwitch);
  const elsewhere = useElsewhere();
  // One that calls nobody any more is not among them.
  const known = chats.find((c) => c.id === id);
  const [title, setTitle] = useState("Chat");
  if (known && titleOf(known) !== title) setTitle(titleOf(known));
  return (
    <ChatView
      id={id}
      issue={row.issue}
      title={title}
      elsewhere={elsewhere?.[id]}
    />
  );
}

/** The panel of the Pipeline tab, for the step that waits. */
function Step({ row, onOpenTask }: { row: InboxRow; onOpenTask: OpenTask }) {
  const { issue } = row;
  const { key } = issue;
  const panel = usePipelinePanel(key);
  const { control, answer, answered } = panel;
  const { view } = panel.loaded;
  if (!view) return <PanelLoading {...panel} />;
  const { run, now } = view;
  const step = run?.scheme.steps.find((s) => s.id === row.step);
  const at = run?.steps[step?.id ?? ""];
  const button = (name: string, ask: (key: string) => Promise<void>) => (
    <button
      type="button"
      disabled={control.busy || answer.busy}
      onClick={() => void control.run(() => ask(key))}
    >
      {name}
    </button>
  );
  const line = (text: ReactNode, act: ReactNode) => (
    <div className="pl-line">
      {act}
      <span className="muted">{text}</span>
    </div>
  );
  return (
    <>
      <PanelErrors {...panel} />
      {row.kind === "ready" &&
        line(
          "It stays until then, or until the task is done in Jira",
          button("Remove from Inbox", fileReady),
        )}
      {run?.left_board &&
        now?.can_continue &&
        // The panel of another interrupted one has the button.
        (at?.state !== "interrupted" || at.why?.kind === "limit") &&
        line(
          "The task left the board, so jirmux paused its pipeline",
          button("Continue", continuePipeline),
        )}
      {run && now && step && (
        <StepPanel
          issue={issue}
          view={view}
          run={run}
          now={now}
          step={step}
          {...panel}
          onAnswered={answered}
          onOpenChat={(id) => onOpenTask(issue, "chats", id)}
          onOpenAnalysis={() => onOpenTask(issue, "analysis", null)}
          onOpenDiff={() => onOpenTask(issue, "diff", null)}
          onOpenPulls={() => onOpenTask(issue, "pulls", null)}
        />
      )}
    </>
  );
}
