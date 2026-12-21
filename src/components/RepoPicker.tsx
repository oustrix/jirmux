import { useEffect, useMemo, useState } from "react";
import { listRepos, type Repo } from "../api";
import { toApiError } from "../errors";
import {
  getRecent,
  type Suggestion,
  sortRepos,
  splitSuggested,
} from "../recentRepos";

const NO_SUGGESTIONS: Suggestion[] = [];

interface Props {
  existing: string[];
  // Repositories the task's analysis picked, most relevant first.
  suggested?: Suggestion[];
  // The analysis predates the task's latest edit.
  outdated?: boolean;
  disabled: boolean;
  onPick: (repo: Repo) => void;
  onCancel?: () => void;
  onError: (msg: string) => void;
}

export default function RepoPicker({
  existing,
  suggested = NO_SUGGESTIONS,
  outdated = false,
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
    const sorted = sortRepos(repos ?? [], getRecent(), existing).filter(
      (r) => !q || r.name.toLowerCase().includes(q),
    );
    return splitSuggested(sorted, suggested);
  }, [repos, filter, existing, suggested]);

  const item = (r: Repo, why?: string | null) => (
    <li key={r.path}>
      <button
        type="button"
        disabled={disabled}
        onClick={() => onPick(r)}
        title={r.path}
      >
        <div className="repo-name-line">{r.name}</div>
        {why && <div className="repo-why muted">{why}</div>}
      </button>
    </li>
  );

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
      {repos !== null &&
        shown.suggested.length === 0 &&
        shown.rest.length === 0 && (
          <div className="muted">No repositories found</div>
        )}
      {shown.suggested.length > 0 && (
        <>
          <div className="repo-section muted">
            {outdated
              ? "Suggested by analysis · outdated"
              : "Suggested by analysis"}
          </div>
          <ul className="repo-list suggested">
            {shown.suggested.map((r) => item(r, r.why))}
          </ul>
          {shown.rest.length > 0 && <hr className="repo-divider" />}
        </>
      )}
      <ul className="repo-list">{shown.rest.map((r) => item(r))}</ul>
    </div>
  );
}
