import { useCallback, useEffect, useState } from "react";
import {
  getIssueDetails,
  type Issue,
  openInJira,
  refreshSessions,
} from "../api";
import { toApiError } from "../errors";
import { usePoll } from "../usePoll";
import AnalysisTab from "./AnalysisTab";
import DescriptionTab from "./DescriptionTab";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";
import KindLabel from "./KindLabel";
import PropsStrip from "./PropsStrip";
import SessionsTab from "./SessionsTab";

interface Props {
  issue: Issue;
  sessionCount: number;
  /** The last board poll's error: the header fields come from the board. */
  boardError: string | null;
  onBack: () => void;
}

const TABS = [
  { id: "description", label: "Description" },
  { id: "analysis", label: "Analysis" },
  { id: "sessions", label: "Sessions" },
] as const;
type TabId = (typeof TABS)[number]["id"];

const DETAILS_POLL_MS = 60_000;

export default function TaskView({
  issue,
  sessionCount,
  boardError,
  onBack,
}: Props) {
  const key = issue.key;
  const [tab, setTab] = useState<TabId>("description");
  const [error, setError] = useState<string | null>(null);
  const details = usePoll(
    useCallback(() => getIssueDetails(key), [key]),
    DETAILS_POLL_MS,
  );

  // Rescan once per opened task (not per switch to Sessions); the watcher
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
          ← Board
        </button>
        <KindLabel issue={issue} />
        <span className="task-key">{key}</span>
        {pollError && <ErrorDot message={pollError} />}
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
              {t.id === "sessions" && sessionCount > 0 && (
                <span className="tab-count">{sessionCount}</span>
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
          {tab === "sessions" && <SessionsTab issue={issue} />}
        </div>
      </div>
    </div>
  );
}
