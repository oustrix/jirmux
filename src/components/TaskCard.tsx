import { memo, useState } from "react";
import type { AnalysisSummary, ChatState, Issue } from "../api";
import { plural } from "../plural";
import { taskKind } from "../taskKind";
import { relativeTime } from "../time";
import KindLabel from "./KindLabel";

interface Props {
  issue: Issue;
  count: number;
  latest: string | null;
  analysis?: AnalysisSummary;
  /** See `cardLine`. Not the object itself, which is made anew with every
   * load: the card is memoized. */
  state?: ChatState;
  line?: string;
  onSelect: (issue: Issue) => void;
  /** Only for a task that can be handed over; it does not fail. */
  onHandOver?: (issue: Issue) => Promise<void>;
}

export default memo(function TaskCard({
  issue,
  count,
  latest,
  analysis,
  state,
  line,
  onSelect,
  onHandOver,
}: Props) {
  const [busy, setBusy] = useState(false);
  const when = latest ? relativeTime(latest) : "";
  const dot = analysis && analysisDot(analysis);
  return (
    <div className={`card kind-${taskKind(issue)}`}>
      <div className="card-key">
        <KindLabel issue={issue} />
        {issue.key}
        {dot && (
          <span className={`analysis-dot ${dot.cls}`} title={dot.title} />
        )}
      </div>
      <button
        type="button"
        className="card-summary"
        aria-label={`${issue.key} ${issue.summary}`}
        onClick={() => onSelect(issue)}
      >
        {issue.summary}
      </button>
      {issue.priority && <div className="card-meta">{issue.priority}</div>}
      {state ? (
        <div className={`card-chat ${state}`}>
          <span className={`chat-dot ${state}`} />
          {line}
        </div>
      ) : (
        count > 0 && (
          <div className="badge">
            {plural(count, "chat")}
            {when && ` · ${when}`}
          </div>
        )
      )}
      {onHandOver && (
        <button
          type="button"
          className="card-factory"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            onHandOver(issue).finally(() => setBusy(false));
          }}
        >
          To factory
        </button>
      )}
    </div>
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
