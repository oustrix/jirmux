import { useCallback, useEffect, useRef, useState } from "react";
import { getBoard, type Issue } from "./api";
import Board from "./components/Board";
import Onboarding from "./components/Onboarding";
import SettingsScreen from "./components/settings/SettingsScreen";
import TaskPanel from "./components/TaskPanel";
import type { ApiError } from "./errors";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useSettingsShortcut } from "./useSettingsShortcut";
import { useUpdater } from "./useUpdater";
import "./styles.css";

export default function App() {
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  // Set the first time `not_configured` is seen and kept until onboarding is
  // done, so polling that already returns data cannot cut it short.
  const [onboarding, setOnboarding] = useState(false);
  // The poll error seen when onboarding finished: it is stale until the
  // refresh started then answers, so the board shows Loading meanwhile.
  const [doneWith, setDoneWith] = useState<ApiError | null>(null);
  const updater = useUpdater();
  const summaries = useSessionSummaries(data?.issues.map((i) => i.key) ?? []);
  const stale = error !== null && error === doneWith;
  const notConfigured = !data && error?.code === "not_configured" && !stale;
  useEffect(() => {
    if (notConfigured) setOnboarding(true);
  }, [notConfigured]);
  const needsOnboarding = onboarding || notConfigured;
  const needsOnboardingRef = useRef(needsOnboarding);
  needsOnboardingRef.current = needsOnboarding;
  useSettingsShortcut(
    useCallback(() => {
      if (!needsOnboardingRef.current) setShowSettings(true);
    }, []),
  );

  const closePanel = useCallback(() => setSelectedKey(null), []);
  const selectIssue = useCallback((i: Issue) => setSelectedKey(i.key), []);
  // Derived: the panel disappears by itself when the issue leaves the sprint.
  const selected = data?.issues.find((i) => i.key === selectedKey) ?? null;

  if (needsOnboarding) {
    return (
      <Onboarding
        onDone={() => {
          setDoneWith(error);
          setOnboarding(false);
          refresh();
        }}
      />
    );
  }
  if (showSettings) {
    return (
      <SettingsScreen
        updater={updater}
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
        {error && !stale ? (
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
