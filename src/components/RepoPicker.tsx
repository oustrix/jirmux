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

export default function RepoPicker({ existing, disabled, onPick, onCancel, onError }: Props) {
  const [repos, setRepos] = useState<Repo[] | null>(null);
  const [filter, setFilter] = useState("");

  useEffect(() => {
    let cancelled = false;
    listRepos()
      .then((r) => !cancelled && setRepos(r))
      .catch((e) => !cancelled && (setRepos([]), onError(toApiError(e).message)));
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
          placeholder="Поиск репозитория…"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        {onCancel && (
          <button type="button" onClick={onCancel}>
            Отмена
          </button>
        )}
      </div>
      {repos === null && <div className="muted">Загрузка…</div>}
      {repos !== null && shown.length === 0 && (
        <div className="muted">Репозитории не найдены</div>
      )}
      <ul className="repo-list">
        {shown.map((r) => (
          <li key={r.path}>
            <button type="button" disabled={disabled} onClick={() => onPick(r)} title={r.path}>
              {r.name}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
