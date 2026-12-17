import { useCallback, useEffect, useRef, useState } from "react";
import {
  type AnalysisState,
  type AnalysisView,
  cancelAnalysis,
  getAnalysis,
  type Issue,
  onAnalysisProgress,
  onAnalysisQueue,
  runAnalysis,
} from "../api";
import { toApiError } from "../errors";
import { relativeTime } from "../time";
import { useTauriEvent } from "../useTauriEvent";
import ErrorBanner from "./ErrorBanner";
import JiraHtml from "./JiraHtml";

const STAGE_LABEL = {
  context: "collecting context",
  select: "selecting repositories",
  deep: "deep analysis",
} as const;

function duration(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  return `${Math.floor(s / 60)}m ${s % 60}s`;
}

function tokens(n: number): string {
  return n < 1000 ? String(n) : `${Math.round(n / 1000)}k`;
}

/** Warning and info lines under the status line. */
function marks(s: AnalysisState): { warn: boolean; text: string }[] {
  const out: { warn: boolean; text: string }[] = [];
  if (s.outdated)
    out.push({ warn: true, text: "Task changed since this analysis" });
  const withoutIndex = s.repos.filter((r) => !r.indexed).map((r) => r.name);
  if (withoutIndex.length > 0)
    out.push({
      warn: true,
      text: `Analysed without code index: ${withoutIndex.join(", ")}`,
    });
  for (const r of s.repos) {
    if (r.default_branch && r.branch !== r.default_branch)
      out.push({
        warn: false,
        text: `${r.name} analysed on ${r.branch}, not ${r.default_branch}`,
      });
    if (r.indexed && r.indexed_branch && r.indexed_branch !== r.branch)
      out.push({
        warn: true,
        text: `${r.name}: index built on ${r.indexed_branch}, checkout on ${r.branch}`,
      });
  }
  return out;
}

const NO_ROOT = "Choose a repository root in Settings to analyse tasks";

function statusLine(view: AnalysisView, done: boolean, now: number): string {
  if (!view.repo_root_set) return NO_ROOT;
  const s = view.state;
  if (!s) return done ? "Not analysed: the task is done" : "Not analysed yet";
  switch (s.status) {
    case "queued":
      return `Queued (${view.queue_position ?? 0} ahead)`;
    case "running": {
      const parts = ["Running"];
      if (s.stage) parts.push(STAGE_LABEL[s.stage]);
      parts.push(`${s.turns} turns`);
      if (s.started_at !== null)
        parts.push(duration(now / 1000 - s.started_at));
      parts.push(`${tokens(s.tokens_in + s.tokens_out)} tokens`);
      return parts.join(" · ");
    }
    case "failed":
      return `Failed: ${s.error ?? "unknown error"}`;
    case "cancelled":
      return "Cancelled";
    case "done":
      return s.finished_at === null
        ? "Analysed"
        : `Analysed ${relativeTime(new Date(s.finished_at * 1000).toISOString())}`;
  }
}

/** Task analysis: status, run controls, caveats and the rendered result. */
export default function AnalysisTab({ issue }: { issue: Issue }) {
  const key = issue.key;
  const [view, setView] = useState<AnalysisView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  // Only the newest request may set the view; older ones and unmounted
  // components are ignored.
  const seq = useRef(0);
  const load = useCallback(() => {
    const id = ++seq.current;
    getAnalysis(key)
      .then((v) => id === seq.current && setView(v))
      .catch((e) => id === seq.current && setError(toApiError(e).message));
  }, [key]);

  useEffect(() => {
    setView(null);
    setError(null);
    load();
    return () => {
      seq.current++;
    };
  }, [load]);

  useTauriEvent(onAnalysisProgress, (s) => {
    if (s.key !== key) return;
    // Progress ticks only change the counters; anything else needs the full view.
    if (s.status === "running" && view?.state?.status === "running")
      setView({ ...view, state: s });
    else load();
  });

  // The queue position is the backend's: ask again whenever the queue moves.
  useTauriEvent<void>(onAnalysisQueue, () => {
    if (view?.state?.status === "queued") load();
  });

  const status = view?.state?.status;
  const active = status === "queued" || status === "running";

  useEffect(() => {
    if (status !== "running") return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [status]);

  const act = (f: (key: string) => Promise<void>) => {
    setError(null);
    f(key)
      .then(load)
      .catch((e) => setError(toApiError(e).message));
  };

  if (!view)
    return error ? (
      <div className="tab-pad">
        <ErrorBanner message={error} />
        <button type="button" onClick={load}>
          Retry
        </button>
      </div>
    ) : (
      <div className="tab-pad muted">Loading…</div>
    );

  const rerun = view.html !== null;
  return (
    <>
      <div className="analysis-head">
        <span className="analysis-title">Analysis</span>
        {/* Always there: during a run it cancels it and queues a new one. */}
        <button
          type="button"
          disabled={!view.repo_root_set}
          onClick={() => act(runAnalysis)}
        >
          {rerun ? "Re-run" : "Run"}
        </button>
      </div>
      {error && (
        <ErrorBanner message={error} onDismiss={() => setError(null)} />
      )}
      <div className={`analysis-status ${status ?? ""}`}>
        <span>
          {status === "running" && "● "}
          {statusLine(view, issue.status_category === "done", now)}
        </span>
        {active && (
          <button type="button" onClick={() => act(cancelAnalysis)}>
            Cancel
          </button>
        )}
      </div>
      {!view.auto_enabled && (
        <div className="analysis-mark muted">Automatic analysis is off</div>
      )}
      {view.state &&
        marks(view.state).map((m) => (
          <div
            key={m.text}
            className={m.warn ? "analysis-mark warn" : "analysis-mark"}
          >
            {m.warn ? "⚠" : "ⓘ"} {m.text}
          </div>
        ))}
      {view.html !== null && <JiraHtml html={view.html} />}
    </>
  );
}
