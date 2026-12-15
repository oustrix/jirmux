import { useEffect, useMemo, useState } from "react";
import { listRepos, type Repo } from "../api";
import { toApiError } from "../errors";
import { getRecent, sortRepos } from "../recentRepos";

interface Props {
  existing: string[];
  disabled: boolean;
  onPick: (repo: Repo) => void;
  onCancel?: () => void;
  onError: (msg: string) => void;
}

export default function RepoPicker({
  existing,
  disabled,
  onPick,
  onCancel,
  onError,
}: Props) {
  const [repos, setRepos] = useState<Repo[] | null>(null);
  const [filter, setFilter] = useState("");

  // biome-ignore lint/correctness/useExhaustiveDependencies: load once on mount; onError is an inline callback from the parent
  useEffect(() => {
    let cancelled = false;
    listRepos()
      .then((r) => {
        if (!cancelled) setRepos(r);
      })
      .catch((e) => {
        if (cancelled) return;
        setRepos([]);
        onError(toApiError(e).message);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const shown = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return sortRepos(repos ?? [], getRecent(), existing).filter(
      (r) => !q || r.name.toLowerCase().includes(q),
    );
  }, [repos, filter, existing]);

  return (
    <div className="picker">
      <div className="picker-head">
        <input
          autoFocus
          placeholder="Search repositories…"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        {onCancel && (
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
        )}
      </div>
      {repos === null && <div className="muted">Loading…</div>}
      {repos !== null && shown.length === 0 && (
        <div className="muted">No repositories found</div>
      )}
      <ul className="repo-list">
        {shown.map((r) => (
          <li key={r.path}>
            <button
              type="button"
              disabled={disabled}
              onClick={() => onPick(r)}
              title={r.path}
            >
              {r.name}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
