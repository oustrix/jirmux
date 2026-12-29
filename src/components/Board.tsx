import { Fragment, useCallback, useRef, useState } from "react";
import type {
  ActiveChat,
  AnalysisSummary,
  Board as BoardData,
  Issue,
  PipelineSummary,
  SessionSummary,
} from "../api";
import { toColumns } from "../board";
import type { ApiError } from "../errors";
import { cardLine, type TaskLine } from "../pipeline";
import { readList, writeList } from "../storedList";
import { groupByKind, KIND_LABELS } from "../taskKind";
import type { useUpdater } from "../useUpdater";
import ErrorBanner from "./ErrorBanner";
import { toFactory } from "./PipelinePanel";
import TaskCard from "./TaskCard";
import TopBar, { type View } from "./TopBar";

// Names of the statuses whose columns are collapsed.
const COLLAPSED_KEY = "jirmux.collapsedStatuses";

interface Props {
  board: BoardData;
  error: string | null;
  summaries: Record<string, SessionSummary>;
  analyses: Record<string, AnalysisSummary>;
  lastOk: Date | null;
  onSelect: (issue: Issue) => void;
  updater: ReturnType<typeof useUpdater>;
  onView: (v: View) => void;
  /** The most urgent active chat of each task. */
  chats: Map<string, ActiveChat>;
  /** Of every task that has one. */
  pipelines: Map<string, PipelineSummary>;
  /** The tasks the board does not show that have one or a chat at work. */
  offBoard: TaskLine[];
}

export default function Board(p: Props) {
  const columns = toColumns(p.board.issues, p.board.status_order);
  const [collapsed, setCollapsed] = useState(() => readList(COLLAPSED_KEY));
  const toggle = (status: string) => {
    const next = collapsed.includes(status)
      ? collapsed.filter((s) => s !== status)
      : [...collapsed, status];
    setCollapsed(next);
    writeList(COLLAPSED_KEY, next);
  };
  const [failure, setFailure] = useState<string | null>(null);
  const { pipelines } = p;
  const latest = useRef(pipelines);
  latest.current = pipelines;
  // Stable: the cards are memoized.
  const give = useCallback(async (issue: Issue) => {
    setFailure(null);
    try {
      const run = latest.current.get(issue.key);
      await toFactory(issue, run?.solution_version ?? 0);
    } catch (e) {
      setFailure(`${issue.key}: ${(e as ApiError).message}`);
    }
  }, []);
  const canHandOver = (i: Issue) =>
    i.status_category !== "done" &&
    (p.pipelines.get(i.key)?.can_hand_over ??
      p.analyses[i.key]?.has_result ??
      false);
  return (
    <div className="board-root">
      <TopBar
        title={p.board.sprint?.name ?? "No active sprint"}
        view="board"
        onView={p.onView}
        error={p.error}
        lastOk={p.lastOk}
        updater={p.updater}
      />
      {failure !== null && (
        <ErrorBanner message={failure} onDismiss={() => setFailure(null)} />
      )}
      {p.offBoard.length > 0 && (
        <div className="off-board">
          Not on the board:
          {p.offBoard.map((t) => (
            <button
              type="button"
              key={t.issue.key}
              title={t.issue.summary}
              onClick={() => p.onSelect(t.issue)}
            >
              <span className={`chat-dot ${t.state}`} />
              {t.issue.key} {t.line}
            </button>
          ))}
        </div>
      )}
      <div className="columns">
        {columns.map((c) => {
          const groups = groupByKind(c.issues);
          const open = !collapsed.includes(c.status);
          return (
            <section className="column" key={c.status}>
              <h2>
                <button
                  type="button"
                  className="column-toggle"
                  aria-expanded={open}
                  onClick={() => toggle(c.status)}
                >
                  <svg
                    className="chevron"
                    viewBox="0 0 10 10"
                    aria-hidden="true"
                  >
                    <path d="M2 3.5 5 6.5 8 3.5" />
                  </svg>
                  {c.status} <span className="count">{c.issues.length}</span>
                  <span className="kind-counts">
                    {groups.map((g) => (
                      <span
                        key={g.kind}
                        className={`kind-count kind-${g.kind}`}
                        title={KIND_LABELS[g.kind]}
                      >
                        {g.issues.length}
                      </span>
                    ))}
                  </span>
                </button>
              </h2>
              {open && (
                <div className="cards">
                  {groups.map((g) => (
                    <Fragment key={g.kind}>
                      <h3 className={`kind-heading kind-${g.kind}`}>
                        {KIND_LABELS[g.kind]}
                      </h3>
                      {g.issues.map((i) => {
                        const does = cardLine(
                          p.chats.get(i.key),
                          p.pipelines.get(i.key),
                        );
                        return (
                          <TaskCard
                            key={i.key}
                            issue={i}
                            count={p.summaries[i.key]?.count ?? 0}
                            latest={p.summaries[i.key]?.latest ?? null}
                            analysis={p.analyses[i.key]}
                            state={does?.state}
                            line={does?.line}
                            onSelect={p.onSelect}
                            onHandOver={canHandOver(i) ? give : undefined}
                          />
                        );
                      })}
                    </Fragment>
                  ))}
                </div>
              )}
            </section>
          );
        })}
      </div>
    </div>
  );
}
