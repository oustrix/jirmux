import { useCallback, useEffect, useLayoutEffect, useState } from "react";
import {
  getIssueDetails,
  type Issue,
  openInJira,
  refreshSessions,
  type TaskRepo,
} from "../api";
import { openChatKey } from "../chats";
import { showInDiff } from "../diffPlace";
import { toApiError } from "../errors";
import { keep } from "../useKept";
import { usePoll } from "../usePoll";
import { useReview } from "../useReview";
import AnalysisTab from "./AnalysisTab";
import ChatSwitcher from "./ChatSwitcher";
import ChatsTab from "./ChatsTab";
import DescriptionTab from "./DescriptionTab";
import DiffTab from "./DiffTab";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";
import KindLabel from "./KindLabel";
import PipelineTab from "./PipelineTab";
import PropsStrip from "./PropsStrip";
import PullsTab from "./PullsTab";

interface Props {
  issue: Issue;
  chatCount: number;
  /** The last board poll's error: the header fields come from the board. */
  boardError: string | null;
  /** Changes when a chat or the pipeline of the task is to be shown; 0: none
   * was. */
  jump: number;
  /** The tab a jump goes to. */
  jumpTo: JumpTo;
  /** The task's pipeline waits for the user. */
  needsYou: boolean;
  /** The page it was opened from. */
  backTo: string;
  onBack: () => void;
  onConnectBitbucket: () => void;
}

const TABS = [
  { id: "description", label: "Description" },
  { id: "analysis", label: "Analysis" },
  { id: "pipeline", label: "Pipeline" },
  { id: "chats", label: "Chats" },
  { id: "diff", label: "Diff" },
  { id: "pulls", label: "Pull requests" },
] as const;
type TabId = (typeof TABS)[number]["id"];
/** The tabs a task can be opened at from elsewhere. */
export type JumpTo = Exclude<TabId, "description">;

const DETAILS_POLL_MS = 60_000;

export default function TaskView({
  issue,
  chatCount,
  boardError,
  jump,
  jumpTo,
  needsYou,
  backTo,
  onBack,
  onConnectBitbucket,
}: Props) {
  const key = issue.key;
  const [tab, setTab] = useState<TabId>("description");
  useLayoutEffect(() => {
    if (jump > 0) setTab(jumpTo);
  }, [jump, jumpTo]);
  const [error, setError] = useState<string | null>(null);
  const details = usePoll(
    useCallback(() => getIssueDetails(key), [key]),
    DETAILS_POLL_MS,
  );

  const [{ comments }] = useReview(key);
  const counts: Partial<Record<TabId, number>> = {
    chats: chatCount,
    diff: comments.length,
  };

  const openDiff = useCallback(
    (repo: TaskRepo, path: string) => {
      showInDiff(key, repo, { kind: "branch" }, path);
      setTab("diff");
    },
    [key],
  );

  const openChat = useCallback(
    (id: string) => {
      keep(openChatKey(key), id);
      setTab("chats");
    },
    [key],
  );

  // Rescan once per opened task (not per switch to Chats); the watcher
  // keeps the index fresh afterwards.
  useEffect(() => {
    refreshSessions().catch(() => {});
  }, []);

  const pollError = boardError ?? details.error?.message ?? null;

  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) onBack();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [onBack]);

  const jira = () => {
    setError(null);
    openInJira(key).catch((e) => setError(toApiError(e).message));
  };

  return (
    <div className="task-view">
      <header className="task-head">
        <button type="button" onClick={onBack}>
          ← {backTo}
        </button>
        <KindLabel issue={issue} />
        <span className="task-key">{key}</span>
        {pollError && <ErrorDot message={pollError} />}
        <ChatSwitcher />
        <button type="button" className="link" onClick={jira}>
          ↗ Jira
        </button>
      </header>
      <div className="task-summary">{issue.summary}</div>
      <PropsStrip issue={issue} details={details.data} />
      {error && (
        <ErrorBanner message={error} onDismiss={() => setError(null)} />
      )}
      <div className="task-body">
        <div className="tab-rail" role="tablist" aria-orientation="vertical">
          {TABS.map((t) => (
            <button
              type="button"
              role="tab"
              key={t.id}
              aria-selected={tab === t.id}
              className={tab === t.id ? "on" : undefined}
              onClick={() => setTab(t.id)}
            >
              <span>{t.label}</span>
              {!!counts[t.id] && (
                <span className="tab-count">{counts[t.id]}</span>
              )}
              {t.id === "pipeline" && needsYou && (
                <span
                  className="chat-dot needs_you"
                  role="img"
                  aria-label="needs you"
                  title="Needs you"
                />
              )}
            </button>
          ))}
        </div>
        <div className="tab-content" role="tabpanel">
          {tab === "description" && (
            <DescriptionTab
              details={details.data}
              error={details.error}
              onRetry={details.refresh}
            />
          )}
          {tab === "analysis" && <AnalysisTab issue={issue} />}
          {tab === "pipeline" && (
            <PipelineTab
              issue={issue}
              onOpenChat={openChat}
              onOpenAnalysis={() => setTab("analysis")}
              onOpenDiff={() => setTab("diff")}
              onOpenPulls={() => setTab("pulls")}
            />
          )}
          {tab === "chats" && (
            <ChatsTab key={jump} issue={issue} onOpenDiff={openDiff} />
          )}
          {tab === "diff" && <DiffTab issue={issue} onOpenChat={openChat} />}
          {tab === "pulls" && (
            <PullsTab
              issue={issue}
              onOpenDiff={() => setTab("diff")}
              onConnectBitbucket={onConnectBitbucket}
            />
          )}
        </div>
      </div>
    </div>
  );
}
