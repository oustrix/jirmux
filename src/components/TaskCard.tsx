import { memo } from "react";
import type { AnalysisSummary, Ask, ChatState, Issue } from "../api";
import { chatLabel } from "../chats";
import { chatFirst, pipelineLine } from "../pipeline";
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
  /** Of the task's pipeline. Not its summary, which is made anew with every
   * load: the card is memoized. */
  pipelineState?: ChatState;
  pipelineLabel?: string;
  onSelect: (issue: Issue) => void;
}

export default memo(function TaskCard({
  issue,
  count,
  latest,
  analysis,
  chatState,
  asks,
  pipelineState,
  pipelineLabel = "",
  onSelect,
}: Props) {
  const when = latest ? relativeTime(latest) : "";
  const dot = analysis && analysisDot(analysis);
  const line =
    pipelineState && !chatFirst(chatState, pipelineState)
      ? {
          state: pipelineState,
          text: pipelineLine({ state: pipelineState, label: pipelineLabel }),
        }
      : chatState && {
          state: chatState,
          text: chatLabel(chatState, asks ?? null),
        };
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
      {line ? (
        <div className={`card-chat ${line.state}`}>
          <span className={`chat-dot ${line.state}`} />
          {line.text}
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
