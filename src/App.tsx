import { useCallback, useState } from "react";
import { getBoard, type Issue } from "./api";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useUpdater } from "./useUpdater";
import Board from "./components/Board";
import TaskPanel from "./components/TaskPanel";
import Settings from "./components/Settings";
import "./styles.css";

export default function App() {
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const updater = useUpdater();
  const summaries = useSessionSummaries(data?.issues.map((i) => i.key) ?? []);

  const closePanel = useCallback(() => setSelectedKey(null), []);
  const selectIssue = useCallback((i: Issue) => setSelectedKey(i.key), []);
  // Derived: the panel disappears by itself when the issue leaves the sprint.
  const selected = data?.issues.find((i) => i.key === selectedKey) ?? null;

  if (showSettings || (!data && error?.code === "not_configured")) {
    return (
      <Settings
        updater={updater}
        onSaved={() => {
          setShowSettings(false);
          refresh();
        }}
        onClose={showSettings ? () => setShowSettings(false) : undefined}
      />
    );
  }
  if (!data) {
    return (
      <div className="placeholder">
        {error ? (
          <>
            <span className="err-text">{error.message}</span>
            <button type="button" onClick={() => setShowSettings(true)}>
              Настройки
            </button>
          </>
        ) : (
          "Загрузка…"
        )}
      </div>
    );
  }
  return (
    <>
      <Board
        board={data}
        error={error?.message ?? null}
        summaries={summaries}
        lastOk={lastOk}
        selectedKey={selectedKey}
        onSelect={selectIssue}
        onRefresh={refresh}
        onOpenSettings={() => setShowSettings(true)}
        updater={updater}
      />
      {selected && (
        <TaskPanel key={selected.key} issue={selected} onClose={closePanel} />
      )}
    </>
  );
}
