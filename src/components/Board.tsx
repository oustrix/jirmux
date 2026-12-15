import { toColumns } from "../board";
import type { Board as BoardData, Issue, SessionSummary } from "../api";
import { hhmmss } from "../time";
import TaskCard from "./TaskCard";
import UpdateButton from "./UpdateButton";
import type { useUpdater } from "../useUpdater";

interface Props {
  board: BoardData;
  error: string | null;
  summaries: Record<string, SessionSummary>;
  lastOk: Date | null;
  selectedKey: string | null;
  onSelect: (issue: Issue) => void;
  onRefresh: () => void;
  onOpenSettings: () => void;
  updater: ReturnType<typeof useUpdater>;
}

export default function Board(p: Props) {
  const columns = toColumns(p.board.issues);
  return (
    <div className="board-root">
      <header className="topbar">
        <h1>{p.board.sprint?.name ?? "Нет активного спринта"}</h1>
        <div className="topbar-right">
          {p.error && <span className="dot error" title={p.error} />}
          {p.lastOk && (
            <span className="updated">обновлено {hhmmss(p.lastOk)}</span>
          )}
          <UpdateButton updater={p.updater} />
          <button type="button" onClick={p.onRefresh}>
            Обновить
          </button>
          <button
            type="button"
            className="icon"
            title="Настройки"
            aria-label="Настройки"
            onClick={p.onOpenSettings}
          >
            ⚙
          </button>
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
                  selected={p.selectedKey === i.key}
                  count={p.summaries[i.key]?.count ?? 0}
                  latest={p.summaries[i.key]?.latest ?? null}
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
