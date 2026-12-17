import { memo } from "react";
import type { Issue } from "../api";
import { relativeTime } from "../time";

interface Props {
  issue: Issue;
  count: number;
  latest: string | null;
  onSelect: (issue: Issue) => void;
}

export default memo(function TaskCard({
  issue,
  count,
  latest,
  onSelect,
}: Props) {
  const when = latest ? relativeTime(latest) : "";
  return (
    <button type="button" className="card" onClick={() => onSelect(issue)}>
      <div className="card-key">{issue.key}</div>
      <div className="card-summary">{issue.summary}</div>
      <div className="card-meta">
        <span>{issue.issue_type}</span>
        {issue.priority && <span>{issue.priority}</span>}
      </div>
      {count > 0 && (
        <div className="badge">
          {count} {plural(count)}
          {when && ` · ${when}`}
        </div>
      )}
    </button>
  );
});

function plural(n: number): string {
  return n === 1 ? "session" : "sessions";
}
