import { memo } from "react";
import type { AnalysisSummary, Ask, ChatState, Issue } from "../api";
import { chatLabel } from "../chats";
import { plural } from "../plural";
import { taskKind } from "../taskKind";
import { relativeTime } from "../time";
import KindLabel from "./KindLabel";

interface Props {
  issue: Issue;
  count: number;
  latest: string | null;
  analysis?: AnalysisSummary;
  /** Of the most urgent active chat. */
  chatState?: ChatState;
  asks?: Ask | null;
  onSelect: (issue: Issue) => void;
}

export default memo(function TaskCard({
  issue,
  count,
  latest,
  analysis,
  chatState,
  asks,
  onSelect,
}: Props) {
  const when = latest ? relativeTime(latest) : "";
  const dot = analysis && analysisDot(analysis);
  return (
    <button
      type="button"
      className={`card kind-${taskKind(issue)}`}
      onClick={() => onSelect(issue)}
    >
      <div className="card-key">
        <KindLabel issue={issue} />
        {issue.key}
        {dot && (
          <span className={`analysis-dot ${dot.cls}`} title={dot.title} />
        )}
      </div>
      <div className="card-summary">{issue.summary}</div>
      {issue.priority && <div className="card-meta">{issue.priority}</div>}
      {chatState ? (
        <div className={`card-chat ${chatState}`}>
          <span className={`chat-dot ${chatState}`} />
          {chatLabel(chatState, asks ?? null)}
        </div>
      ) : (
        count > 0 && (
          <div className="badge">
            {plural(count, "chat")}
            {when && ` · ${when}`}
          </div>
        )
      )}
    </button>
  );
});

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
