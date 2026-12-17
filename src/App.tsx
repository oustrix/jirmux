import { useCallback, useState } from "react";
import { getBoard, type Issue } from "./api";
import Board from "./components/Board";
import Settings from "./components/Settings";
import TaskView from "./components/TaskView";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useSettingsShortcut } from "./useSettingsShortcut";
import { useUpdater } from "./useUpdater";
import "./styles.css";

export default function App() {
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const updater = useUpdater();
  const summaries = useSessionSummaries(data?.issues.map((i) => i.key) ?? []);
  useSettingsShortcut(useCallback(() => setShowSettings(true), []));

  const backToBoard = useCallback(() => setSelectedKey(null), []);
  const selectIssue = useCallback((i: Issue) => setSelectedKey(i.key), []);
  // Derived: the task view closes by itself when the issue leaves the sprint.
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
              Settings
            </button>
          </>
        ) : (
          "Loading…"
        )}
      </div>
    );
  }
  if (selected) {
    return (
      <TaskView
        key={selected.key}
        issue={selected}
        sessionCount={summaries[selected.key]?.count ?? 0}
        boardError={error?.message ?? null}
        onBack={backToBoard}
      />
    );
  }
  return (
    <Board
      board={data}
      error={error?.message ?? null}
      summaries={summaries}
      lastOk={lastOk}
      onSelect={selectIssue}
      updater={updater}
    />
  );
}
