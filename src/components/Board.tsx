import type {
  AnalysisSummary,
  Board as BoardData,
  Issue,
  SessionSummary,
} from "../api";
import { toColumns } from "../board";
import { updatedAt } from "../time";
import type { useUpdater } from "../useUpdater";
import ErrorDot from "./ErrorDot";
import TaskCard from "./TaskCard";
import UpdateButton from "./UpdateButton";

interface Props {
  board: BoardData;
  error: string | null;
  summaries: Record<string, SessionSummary>;
  analyses: Record<string, AnalysisSummary>;
  lastOk: Date | null;
  onSelect: (issue: Issue) => void;
  updater: ReturnType<typeof useUpdater>;
}

export default function Board(p: Props) {
  const columns = toColumns(p.board.issues, p.board.status_order);
  return (
    <div className="board-root">
      <header className="topbar">
        <h1>{p.board.sprint?.name ?? "No active sprint"}</h1>
        <div className="topbar-right">
          {p.error && <ErrorDot message={p.error} />}
          {p.lastOk && (
            <span className="updated">updated {updatedAt(p.lastOk)}</span>
          )}
          <UpdateButton updater={p.updater} />
        </div>
      </header>
      <div className="columns">
        {columns.map((c) => (
          <section className="column" key={c.status}>
            <h2>
              {c.status} <span className="count">{c.issues.length}</span>
            </h2>
            <div className="cards">
              {c.issues.map((i) => (
                <TaskCard
                  key={i.key}
                  issue={i}
                  count={p.summaries[i.key]?.count ?? 0}
                  latest={p.summaries[i.key]?.latest ?? null}
                  analysis={p.analyses[i.key]}
                  onSelect={p.onSelect}
                />
              ))}
            </div>
          </section>
        ))}
      </div>
    </div>
  );
}
