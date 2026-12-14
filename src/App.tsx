import { useCallback, useEffect, useState } from "react";
import { getBoard } from "./api";
import { usePoll } from "./usePoll";
import Board from "./components/Board";
import TaskPanel from "./components/TaskPanel";
import Settings from "./components/Settings";
import "./styles.css";

export default function App() {
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);

  const closePanel = useCallback(() => setSelectedKey(null), []);
  const selected = data?.issues.find((i) => i.key === selectedKey) ?? null;

  // Close the panel if the selected issue left the sprint.
  useEffect(() => {
    if (data && selectedKey && !selected) setSelectedKey(null);
  }, [data, selectedKey, selected]);

  if (showSettings || (!data && error === "not_configured")) {
    return (
      <Settings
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
            <span className="err-text">{error}</span>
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
      error={error}
      lastOk={lastOk}
      selectedKey={selectedKey}
      onSelect={(i) => setSelectedKey(i.key)}
      onRefresh={refresh}
      onOpenSettings={() => setShowSettings(true)}
    />
    {selected && <TaskPanel key={selected.key} issue={selected} onClose={closePanel} />}
    </>
  );
}
