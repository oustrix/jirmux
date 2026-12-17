import { useCallback, useEffect, useState } from "react";
import { getIssueDetails, type Issue, openInJira } from "../api";
import { toApiError } from "../errors";
import { usePoll } from "../usePoll";
import PropsStrip from "./PropsStrip";
import SessionsTab from "./SessionsTab";

interface Props {
  issue: Issue;
  sessionCount: number;
  onBack: () => void;
}

const TABS = [
  { id: "description", label: "Description" },
  { id: "sessions", label: "Sessions" },
] as const;
type TabId = (typeof TABS)[number]["id"];

const DETAILS_POLL_MS = 60_000;

export default function TaskView({ issue, sessionCount, onBack }: Props) {
  const key = issue.key;
  const [tab, setTab] = useState<TabId>("description");
  const [error, setError] = useState<string | null>(null);
  const details = usePoll(
    useCallback(() => getIssueDetails(key), [key]),
    DETAILS_POLL_MS,
  );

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
        <span className="task-key">{key}</span>
        <button type="button" className="link" onClick={jira}>
          ↗ Jira
        </button>
      </header>
      <div className="task-summary">
        {details.data?.summary ?? issue.summary}
      </div>
      <PropsStrip issue={issue} details={details.data} />
      {error && (
        <div className="task-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            aria-label="Dismiss"
            onClick={() => setError(null)}
          >
            ✕
          </button>
        </div>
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
            <div className="muted">
              {details.data
                ? ""
                : details.error
                  ? details.error.message
                  : "Loading…"}
            </div>
          )}
          {tab === "sessions" && <SessionsTab issue={issue} />}
        </div>
      </div>
    </div>
  );
}
