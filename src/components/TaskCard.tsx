import { useCallback, useEffect, useState } from "react";
import { getTaskSessions, onSessionsChanged, type Issue } from "../api";
import { relativeTime } from "../time";

interface Props {
  issue: Issue;
  selected: boolean;
  onSelect: (issue: Issue) => void;
}

export default function TaskCard({ issue, selected, onSelect }: Props) {
  const [info, setInfo] = useState<{ count: number; latest: string | null } | null>(
    null,
  );

  const load = useCallback(() => {
    getTaskSessions(issue.key)
      .then((groups) => {
        const all = groups.flatMap((g) => g.sessions);
        const latest = all.reduce<string | null>(
          (m, s) =>
            s.last_activity && (!m || s.last_activity > m) ? s.last_activity : m,
          null,
        );
        setInfo({ count: all.length, latest });
      })
      .catch(() => {});
  }, [issue.key]);

  useEffect(() => {
    load();
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    onSessionsChanged(load)
      .then((u) => (cancelled ? u() : (unlisten = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [load]);

  const when = info?.latest ? relativeTime(info.latest) : "";
  return (
    <button
      type="button"
      className={"card" + (selected ? " selected" : "")}
      onClick={() => onSelect(issue)}
    >
      <div className="card-key">{issue.key}</div>
      <div className="card-summary">{issue.summary}</div>
      <div className="card-meta">
        <span>{issue.issue_type}</span>
        {issue.priority && <span>{issue.priority}</span>}
      </div>
      {info && info.count > 0 && (
        <div className="badge">
          {info.count} {plural(info.count)}
          {when && ` · ${when}`}
        </div>
      )}
    </button>
  );
}

function plural(n: number): string {
  const m10 = n % 10;
  const m100 = n % 100;
  if (m10 === 1 && m100 !== 11) return "сессия";
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return "сессии";
  return "сессий";
}
