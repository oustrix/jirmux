import { useState } from "react";
import { getBoard } from "./api";
import { usePoll } from "./usePoll";
import Board from "./components/Board";
import Settings from "./components/Settings";
import "./styles.css";

export default function App() {
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);

  if (showSettings || (!data && error === "not_configured")) {
    return <Settings />;
  }
  if (!data) {
    return (
      <div className="placeholder">
        {error ? <span className="err-text">{error}</span> : "Загрузка…"}
      </div>
    );
  }
  return (
    <Board
      board={data}
      error={error}
      lastOk={lastOk}
      selectedKey={selectedKey}
      onSelect={(i) => setSelectedKey(i.key)}
      onRefresh={refresh}
      onOpenSettings={() => setShowSettings(true)}
    />
  );
}
