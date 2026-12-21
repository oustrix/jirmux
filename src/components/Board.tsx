import type {
  AnalysisSummary,
  Board as BoardData,
  Issue,
  SessionSummary,
} from "../api";
import { toColumns } from "../board";
import type { useUpdater } from "../useUpdater";
import TaskCard from "./TaskCard";
import TopBar, { type View } from "./TopBar";

interface Props {
  board: BoardData;
  error: string | null;
  summaries: Record<string, SessionSummary>;
  analyses: Record<string, AnalysisSummary>;
  lastOk: Date | null;
  onSelect: (issue: Issue) => void;
  updater: ReturnType<typeof useUpdater>;
  onView: (v: View) => void;
}

export default function Board(p: Props) {
  const columns = toColumns(p.board.issues, p.board.status_order);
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
