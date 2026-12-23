import { memo, useContext, useEffect, useState } from "react";
import {
  type ActionOutput,
  type ChatItem,
  type ChatState,
  chatActionOutput,
} from "../api";
import { atWork } from "../chats";
import { DiffLink } from "../diffLink";
import { toApiError } from "../errors";
import { plural } from "../plural";
import ChatRequest from "./ChatRequest";
import DiffView from "./DiffView";
import JiraHtml from "./JiraHtml";
import LineCounts from "./LineCounts";

type Action = Extract<ChatItem, { kind: "action" }>;
type Row = Exclude<ChatItem, { kind: "action" }> | Action[];

/** Doing and done, by tool. */
const VERBS: Record<string, [string, string]> = {
  Bash: ["Running", "Ran"],
  Read: ["Reading", "Read"],
  Edit: ["Editing", "Edited"],
  MultiEdit: ["Editing", "Edited"],
  Write: ["Writing", "Wrote"],
  Grep: ["Searching", "Searched"],
  Glob: ["Searching", "Searched"],
};

/** An interrupted action and a denied one look the same in the transcript. */
const BAD: Partial<Record<Action["status"], string>> = {
  failed: "failed",
  denied: "stopped",
};

const toolName = (tool: string) =>
  tool.replace(/^mcp__/, "").replace("__", ": ");
const verb = (a: Action, doing: boolean) =>
  VERBS[a.tool]?.[doing ? 0 : 1] ?? toolName(a.tool);

/** Actions that follow each other become one row. */
function toRows(items: ChatItem[]): Row[] {
  const rows: Row[] = [];
  for (const i of items) {
    const last = rows.at(-1);
    if (i.kind !== "action") rows.push(i);
    else if (Array.isArray(last)) last.push(i);
    else rows.push([i]);
  }
  return rows;
}

const ActionRow = memo(function ActionRow({
  chatId,
  action: a,
  live,
}: {
  chatId: string;
  action: Action;
  live: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [output, setOutput] = useState<ActionOutput | null>(null);
  const doing = live && a.status === "running";
  const link = useContext(DiffLink);
  const openDiff = a.file !== null && a.status === "done" && link(a.file);

  // biome-ignore lint/correctness/useExhaustiveDependencies: the output is complete once the status changes
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    chatActionOutput(chatId, a.id)
      .then((o) => !cancelled && setOutput(o))
      .catch(
        (e) =>
          !cancelled && setOutput({ text: toApiError(e).message, diff: null }),
      );
    return () => {
      cancelled = true;
    };
  }, [open, chatId, a.id, a.status]);

  return (
    <details
      className="chat-action"
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary>
        {openDiff && (
          <button
            type="button"
            className="link"
            onClick={(e) => {
              // It would unfold the action too.
              e.preventDefault();
              openDiff();
            }}
          >
            Open in Diff
          </button>
        )}
        <span>{verb(a, doing)}</span> <code>{a.detail}</code>
        <LineCounts added={a.added} removed={a.removed} />
        {BAD[a.status] && <span className="action-bad">{BAD[a.status]}</span>}
      </summary>
      {open &&
        output !== null &&
        (output.diff ? (
          <DiffView diff={output.diff} />
        ) : (
          <pre>{output.text || "No output"}</pre>
        ))}
    </details>
  );
});

interface GroupProps {
  chatId: string;
  actions: Action[];
  live: boolean;
}

/** The array is new on every update; unchanged actions stay the same objects. */
const sameGroup = (a: GroupProps, b: GroupProps) =>
  a.live === b.live &&
  a.chatId === b.chatId &&
  a.actions.length === b.actions.length &&
  a.actions.every((x, i) => x === b.actions[i]);

const ActionGroup = memo(function ActionGroup({
  chatId,
  actions,
  live,
}: GroupProps) {
  const now = live && actions.findLast((a) => a.status === "running");
  const files = new Set(actions.flatMap((a) => (a.file ? [a.file] : []))).size;
  const sum = (k: "added" | "removed") => actions.reduce((n, a) => n + a[k], 0);
  return (
    <details className="chat-group">
      <summary>
        {now ? (
          `${verb(now, true)} ${now.detail}`
        ) : (
          <>
            {plural(actions.length, "action")}
            {files > 0 && ` · ${plural(files, "file")} edited`}
            <LineCounts added={sum("added")} removed={sum("removed")} />
          </>
        )}
      </summary>
      {actions.map((a) => (
        <ActionRow key={a.id} chatId={chatId} action={a} live={live} />
      ))}
    </details>
  );
}, sameGroup);

/** Nothing on the screen moves: Claude is thinking. */
function isThinking(items: ChatItem[]): boolean {
  const last = items.at(-1);
  if (!last) return true;
  if (last.kind === "action") return last.status !== "running";
  return last.kind !== "text";
}

const TextRow = memo(function TextRow({ html }: { html: string }) {
  return <JiraHtml html={html} className="chat-text" />;
});

export default function ChatFeed({
  chatId,
  items,
  state,
}: {
  chatId: string;
  items: ChatItem[];
  state: ChatState;
}) {
  const live = atWork(state);
  const rows = toRows(items);
  let speaker = "";
  return (
    <>
      {rows.map((row) => {
        const one = Array.isArray(row) ? null : row;
        const who = one?.kind === "user" ? "You" : "Claude";
        const named = one?.kind !== "notice" && who !== speaker;
        if (named) speaker = who;
        const id = Array.isArray(row) ? row[0].id : row.id;
        return (
          <div className="chat-item" key={id}>
            <div className={`chat-who ${who === "You" ? "you" : ""}`}>
              {named && who}
            </div>
            <div className="chat-body">
              {Array.isArray(row) && (
                <ActionGroup chatId={chatId} actions={row} live={live} />
              )}
              {one?.kind === "user" && (
                <div className="chat-user">{one.text}</div>
              )}
              {one?.kind === "text" && <TextRow html={one.html} />}
              {one?.kind === "notice" && (
                <div className="chat-notice">{one.text}</div>
              )}
              {one?.kind === "request" && (
                <ChatRequest chatId={chatId} item={one} />
              )}
            </div>
          </div>
        );
      })}
      {state === "working" && isThinking(items) && (
        <div className="chat-item">
          <div className="chat-who" />
          <div className="chat-notice">Thinking…</div>
        </div>
      )}
    </>
  );
}
