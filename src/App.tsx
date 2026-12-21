import { useCallback, useEffect, useRef, useState } from "react";
import { getBoard, type Issue, onOpenSettings, type Planning } from "./api";
import Board from "./components/Board";
import Onboarding from "./components/Onboarding";
import Pager from "./components/Pager";
import PlanningView from "./components/PlanningView";
import SettingsScreen from "./components/settings/SettingsScreen";
import TaskView from "./components/TaskView";
import type { View } from "./components/TopBar";
import type { ApiError } from "./errors";
import { createJiraStore } from "./jiraStore";
import { useAnalysisStates } from "./useAnalysisStates";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useTauriEvent } from "./useTauriEvent";
import { useUpdater } from "./useUpdater";
import "./styles.css";

const notConfigured = (e: ApiError) => e.code === "not_configured";

export default function App() {
  // Polling pauses on `not_configured`: only onboarding's refresh can end it,
  // so the wizard stays up until onDone even after Connect.
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000, {
    pauseOn: notConfigured,
  });
  // The task's page stays mounted until it has slid off the screen; `from`
  // keeps its left neighbour, the view it was opened from.
  const [task, setTask] = useState<{ key: string; from: View } | null>(null);
  const [taskOpen, setTaskOpen] = useState(false);
  // Kept while a task is open: Back returns to the view it was opened from.
  const [view, setView] = useState<View>("board");
  const planningCache = useRef<Planning | null>(null);
  // Bumped when Jira settings change: the planning tab starts over, without
  // the old connection's cached answer.
  const [planningGen, setPlanningGen] = useState(0);
  const jiraChanged = useCallback(() => {
    planningCache.current = null;
    setPlanningGen((g) => g + 1);
    refresh();
  }, [refresh]);
  const [showSettings, setShowSettings] = useState(false);
  const showSettingsRef = useRef(showSettings);
  showSettingsRef.current = showSettings;
  // Lives as long as the app: a Jira check outlives the settings screen.
  const [jira] = useState(createJiraStore);
  // A Jira check that ended after settings closed: the board must follow
  // what it persisted, and a failure is shown on the board until the next
  // check or until settings open (where the Jira section shows it as well).
  const [jiraFailure, setJiraFailure] = useState<string | null>(null);
  useEffect(
    () =>
      jira.onSettled(({ persisted, error }) => {
        if (showSettingsRef.current) return;
        setJiraFailure(
          error ? `Jira settings not saved: ${error.message}` : null,
        );
        if (persisted) jiraChanged();
      }),
    [jira, jiraChanged],
  );
  // A closed task still sliding away hides Planning, and settings would cut
  // its slide short: it goes at once.
  const dropClosedTask = () => {
    if (!taskOpen) setTask(null);
  };
  const showView = (v: View) => {
    dropClosedTask();
    setView(v);
  };
  const openSettings = () => {
    dropClosedTask();
    setJiraFailure(null);
    setShowSettings(true);
  };
  const updater = useUpdater();
  const keys = data?.issues.map((i) => i.key) ?? [];
  const summaries = useSessionSummaries(keys);
  const analyses = useAnalysisStates(keys);
  const onboarding = !data && error !== null && notConfigured(error);
  useTauriEvent<void>(onOpenSettings, () => {
    if (!onboarding) openSettings();
  });

  const closeTask = useCallback(() => setTaskOpen(false), []);
  // Stable: a new identity would render every card in the middle of a swipe.
  const openTask = useCallback((key: string, from: View) => {
    setTask({ key, from });
    setTaskOpen(true);
  }, []);
  const selectIssue = useCallback(
    (i: Issue) => openTask(i.key, "board"),
    [openTask],
  );
  // Derived: the task view closes by itself when the issue leaves the sprint.
  const selected = data?.issues.find((i) => i.key === task?.key) ?? null;

  if (onboarding) return <Onboarding onDone={refresh} />;
  if (showSettings) {
    return (
      <SettingsScreen
        updater={updater}
        jira={jira}
        onClose={(changed) => {
          // Here, not in the screen's unmount: StrictMode's mock unmount
          // would drop an outcome the screen has not shown yet.
          jira.endVisit();
          setShowSettings(false);
          if (changed) jiraChanged();
        }}
      />
    );
  }
  if (!data) {
    const message = jiraFailure ?? error?.message;
    return (
      <div className="placeholder">
        {message ? (
          <>
            <span className="err-text">{message}</span>
            <button type="button" onClick={openSettings}>
              Settings
            </button>
          </>
        ) : (
          "Loading…"
        )}
      </div>
    );
  }
  const boardError = jiraFailure ?? error?.message ?? null;
  const page = selected && taskOpen ? "task" : view;
  return (
    <Pager
      current={page}
      onChange={(id) => {
        setTaskOpen(id === "task");
        if (id !== "task") setView(id);
      }}
      onSettle={(id) => {
        if (id !== "task") setTask(null);
      }}
      pages={[
        {
          id: "board",
          node: (
            <Board
              board={data}
              onView={showView}
              error={boardError}
              summaries={summaries}
              analyses={analyses}
              lastOk={lastOk}
              onSelect={selectIssue}
              updater={updater}
            />
          ),
        },
        {
          id: "planning",
          hidden: selected !== null && task?.from === "board",
          node: (
            <PlanningView
              key={planningGen}
              active={page === "planning"}
              cache={planningCache}
              settingsError={jiraFailure}
              updater={updater}
              onSelect={(key) => openTask(key, "planning")}
              onView={showView}
            />
          ),
        },
        ...(selected
          ? [
              {
                id: "task" as const,
                node: (
                  <TaskView
                    key={selected.key}
                    issue={selected}
                    sessionCount={summaries[selected.key]?.count ?? 0}
                    boardError={boardError}
                    onBack={closeTask}
                  />
                ),
              },
            ]
          : []),
      ]}
    />
  );
}
