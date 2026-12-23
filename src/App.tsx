import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import {
  type ActiveChat,
  busyChats,
  getBoard,
  type Issue,
  type OpenChat,
  onOpenChat,
  onOpenSettings,
  onQuitRequested,
  type PipelineSummary,
  type Planning,
  quitApp,
} from "./api";
import { atWork, chatLabel, openChatKey, URGENCY } from "./chats";
import Board, { type OffBoard } from "./components/Board";
import { ChatSwitch } from "./components/ChatSwitcher";
import Onboarding from "./components/Onboarding";
import Pager from "./components/Pager";
import PlanningView from "./components/PlanningView";
import QuitDialog from "./components/QuitDialog";
import SettingsScreen from "./components/settings/SettingsScreen";
import TaskView from "./components/TaskView";
import type { View } from "./components/TopBar";
import type { ApiError } from "./errors";
import { createJiraStore } from "./jiraStore";
import { chatFirst, pipelineLine } from "./pipeline";
import type { SectionId } from "./settingsSearch";
import { useActiveChats } from "./useActiveChats";
import { useAnalysisStates } from "./useAnalysisStates";
import { keep } from "./useKept";
import { usePipelineSummaries } from "./usePipelines";
import { usePoll } from "./usePoll";
import { useSessionSummaries } from "./useSessionSummaries";
import { useTauriEvent } from "./useTauriEvent";
import { useUpdater } from "./useUpdater";
import "./styles.css";

const notConfigured = (e: ApiError) => e.code === "not_configured";

/** One line for each, the most urgent first. */
function listOffBoard(
  issues: Issue[],
  chats: ActiveChat[],
  pipelines: PipelineSummary[],
): OffBoard[] {
  const listed = new Set(issues.map((i) => i.key));
  // Of each task, its most urgent chat at work: an unseen end does not hide it.
  const working = new Map<string, ActiveChat>();
  for (const c of chats)
    if (atWork(c.state) && !working.has(c.issue.key))
      working.set(c.issue.key, c);
  const ofChat = (c: ActiveChat) => ({
    issue: c.issue,
    state: c.state,
    line: chatLabel(c.state, c.asks),
  });
  const all: OffBoard[] = pipelines.map((p) => {
    const chat = working.get(p.issue.key);
    working.delete(p.issue.key);
    return chat && chatFirst(chat.state, p.state)
      ? ofChat(chat)
      : { issue: p.issue, state: p.state, line: pipelineLine(p) };
  });
  return all
    .concat([...working.values()].map(ofChat))
    .filter((t) => !listed.has(t.issue.key))
    .sort((a, b) => URGENCY[a.state] - URGENCY[b.state]);
}

export default function App() {
  // Polling pauses on `not_configured`: only onboarding's refresh can end it,
  // so the wizard stays up until onDone even after Connect.
  const { data, error, lastOk, refresh } = usePoll(getBoard, 10_000, {
    pauseOn: notConfigured,
  });
  // The task's page stays mounted until it has slid off the screen; `from`
  // keeps its left neighbour, the view it was opened from; `jump` is new each
  // time one of its chats or its pipeline (`jumpTo`) is to be shown; `pinned`
  // is the issue as it was, for a task that stays open although the board does
  // not have it.
  const [task, setTask] = useState<{
    key: string;
    from: View;
    jump: number;
    jumpTo: "chats" | "pipeline";
    pinned: Issue | null;
  } | null>(null);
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
  /** The section settings open at; `null`: they are closed. */
  const [settings, setSettings] = useState<SectionId | null>(null);
  const showSettings = settings !== null;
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
  const openSettings = (start: SectionId = "jira") => {
    dropClosedTask();
    setJiraFailure(null);
    setSettings(start);
  };
  const closeSettings = (changed: boolean) => {
    // Here, not in the screen's unmount: StrictMode's mock unmount
    // would drop an outcome the screen has not shown yet.
    jira.endVisit();
    setSettings(null);
    if (changed) jiraChanged();
  };
  const [quitting, setQuitting] = useState<{
    busy: number;
    action: "Quit" | "Restart";
  } | null>(null);
  useTauriEvent(onQuitRequested, (busy) =>
    setQuitting({ busy, action: "Quit" }),
  );
  const plainUpdater = useUpdater();
  // A restart ends the chats like a quit does, but nothing can stop it later.
  const updater = {
    ...plainUpdater,
    restart: () => {
      busyChats()
        .catch(() => 0)
        .then((busy) =>
          busy > 0
            ? setQuitting({ busy, action: "Restart" })
            : plainUpdater.restart(),
        );
    },
  };
  const withDialog = (page: ReactNode) => (
    <>
      {page}
      {quitting && (
        <QuitDialog
          key={quitting.action}
          {...quitting}
          onCancel={() => setQuitting(null)}
          onConfirm={() => {
            setQuitting(null);
            if (quitting.action === "Restart") plainUpdater.restart();
            else quitApp().catch(() => {});
          }}
        />
      )}
    </>
  );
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
    setTask({ key, from, jump: 0, jumpTo: "chats", pinned: null });
    setTaskOpen(true);
  }, []);
  const selectIssue = useCallback(
    (i: Issue) => openTask(i.key, "board"),
    [openTask],
  );
  const active = useActiveChats();
  const pipelines = usePipelineSummaries();
  // The task view closes by itself when the issue leaves the sprint, unless it
  // has a pipeline, a chat is active in it or it was opened for one: then it
  // stays until the user leaves, with the issue as it was.
  const onBoard = data?.issues.find((i) => i.key === task?.key);
  const liveIssue = (
    active.find((t) => t.issue.key === task?.key) ??
    pipelines.find((p) => p.issue.key === task?.key)
  )?.issue;
  if (task && liveIssue && !onBoard && task.pinned?.key !== task.key)
    setTask({ ...task, pinned: liveIssue });
  const selected = onBoard ?? liveIssue ?? task?.pinned ?? null;
  // Sorted, so the first one of a task is its most urgent.
  const chatByTask = new Map<string, ActiveChat>();
  for (const c of active)
    if (!chatByTask.has(c.issue.key)) chatByTask.set(c.issue.key, c);
  const pipelineByTask = new Map<string, PipelineSummary>(
    pipelines.map((p) => [p.issue.key, p]),
  );
  const offBoard = listOffBoard(data?.issues ?? [], active, pipelines);

  const openChat = ({ id, issue }: OpenChat) => {
    // What was saved there is not known here: the board asks again.
    if (showSettings) closeSettings(true);
    if (id !== null) keep(openChatKey(issue.key), id);
    setTask((t) => ({
      key: issue.key,
      // An open task leaves `view` as it was.
      from: view,
      jump: (t?.jump ?? 0) + 1,
      // News without a chat are about the pipeline.
      jumpTo: id === null ? "pipeline" : "chats",
      // The task may have left the sprint, and the chat may be at rest.
      pinned: issue,
    }));
    setTaskOpen(true);
  };
  useTauriEvent(onOpenChat, openChat);

  if (onboarding) return withDialog(<Onboarding onDone={refresh} />);
  if (showSettings) {
    return withDialog(
      <SettingsScreen
        updater={updater}
        jira={jira}
        start={settings}
        onClose={closeSettings}
      />,
    );
  }
  if (!data) {
    const message = jiraFailure ?? error?.message;
    return withDialog(
      <div className="placeholder">
        {message ? (
          <>
            <span className="err-text">{message}</span>
            <button type="button" onClick={() => openSettings()}>
              Settings
            </button>
          </>
        ) : (
          "Loading…"
        )}
      </div>,
    );
  }
  const boardError = jiraFailure ?? error?.message ?? null;
  const page = selected && taskOpen ? "task" : view;
  return withDialog(
    <ChatSwitch
      value={{
        chats: active,
        open: openChat,
        pipelines,
        openPipeline: (issue) => openChat({ id: null, issue }),
      }}
    >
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
                chats={chatByTask}
                pipelines={pipelineByTask}
                offBoard={offBoard}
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
                      chatCount={summaries[selected.key]?.count ?? 0}
                      boardError={boardError}
                      jump={task?.jump ?? 0}
                      jumpTo={task?.jumpTo ?? "chats"}
                      needsYou={
                        pipelineByTask.get(selected.key)?.state === "needs_you"
                      }
                      onBack={closeTask}
                      onConnectBitbucket={() => openSettings("bitbucket")}
                    />
                  ),
                },
              ]
            : []),
        ]}
      />
    </ChatSwitch>,
  );
}
