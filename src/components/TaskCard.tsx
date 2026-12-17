import { memo } from "react";
import type { AnalysisSummary, Issue } from "../api";
import { relativeTime } from "../time";

interface Props {
  issue: Issue;
  count: number;
  latest: string | null;
  analysis?: AnalysisSummary;
  onSelect: (issue: Issue) => void;
}

export default memo(function TaskCard({
  issue,
  count,
  latest,
  analysis,
  onSelect,
}: Props) {
  const when = latest ? relativeTime(latest) : "";
  const dot = analysis && analysisDot(analysis);
  return (
    <button type="button" className="card" onClick={() => onSelect(issue)}>
      <div className="card-key">
        {issue.key}
        {dot && (
          <span className={`analysis-dot ${dot.cls}`} title={dot.title} />
        )}
      </div>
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

function analysisDot(
  a: AnalysisSummary,
): { cls: string; title: string } | null {
  if (a.status === "queued") return { cls: "queued", title: "Analysis queued" };
  if (a.status === "running") return { cls: "running", title: "Analysing…" };
  if (a.status === "failed") return { cls: "failed", title: "Analysis failed" };
  if (a.status === "done" || a.has_result)
    return a.outdated
      ? { cls: "outdated", title: "Analysis outdated" }
      : { cls: "done", title: "Analysed" };
  return null;
}
