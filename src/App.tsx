import { useCallback, useState } from "react";
import { getBoard, type Issue } from "./api";
import Board from "./components/Board";
import Onboarding from "./components/Onboarding";
import SettingsScreen from "./components/settings/SettingsScreen";
import TaskPanel from "./components/TaskPanel";
import type { ApiError } from "./errors";
import { createJiraStore } from "./jiraStore";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useSettingsShortcut } from "./useSettingsShortcut";
import { useUpdater } from "./useUpdater";
import "./styles.css";

const notConfigured = (e: ApiError) => e.code === "not_configured";

export default function App() {
  // Polling pauses on `not_configured`: only onboarding's refresh can end it,
  // so the wizard stays up until onDone even after Connect.
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000, {
    pauseOn: notConfigured,
  });
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  // Lives as long as the app: a Jira check outlives the settings screen.
  const [jira] = useState(createJiraStore);
  const updater = useUpdater();
  const summaries = useSessionSummaries(data?.issues.map((i) => i.key) ?? []);
  const onboarding = !data && error !== null && notConfigured(error);
  useSettingsShortcut(() => {
    if (!onboarding) setShowSettings(true);
  });

  const closePanel = useCallback(() => setSelectedKey(null), []);
  const selectIssue = useCallback((i: Issue) => setSelectedKey(i.key), []);
  // Derived: the panel disappears by itself when the issue leaves the sprint.
  const selected = data?.issues.find((i) => i.key === selectedKey) ?? null;

  if (onboarding) return <Onboarding onDone={refresh} />;
  if (showSettings) {
    return (
      <SettingsScreen
        updater={updater}
        jira={jira}
        onClose={(changed) => {
          setShowSettings(false);
          if (changed) refresh();
        }}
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
  return (
    <>
      <Board
        board={data}
        error={error?.message ?? null}
        summaries={summaries}
        lastOk={lastOk}
        selectedKey={selectedKey}
        onSelect={selectIssue}
        updater={updater}
      />
      {selected && (
        <TaskPanel key={selected.key} issue={selected} onClose={closePanel} />
      )}
    </>
  );
}
