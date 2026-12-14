import { useCallback, useEffect, useState } from "react";
import {
  createWorktreeAndStart,
  getTaskSessions,
  onSessionsChanged,
  openInJira,
  planWorktree,
  resumeSession,
  startSession,
  type Issue,
  type Repo,
  type RepoSessions,
  type WorktreePlan,
} from "../api";
import { pushRecent } from "../recentRepos";
import { relativeTime } from "../time";
import ConfirmWorktree from "./ConfirmWorktree";
import RepoPicker from "./RepoPicker";

interface Props {
  issue: Issue;
  onClose: () => void;
}

export default function TaskPanel({ issue, onClose }: Props) {
  const key = issue.key;
  const [groups, setGroups] = useState<RepoSessions[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  const [pending, setPending] = useState<{ repo: Repo; plan: WorktreePlan } | null>(null);

  const load = useCallback(() => {
    getTaskSessions(key)
      .then(setGroups)
      .catch((e) => setError(String(e)));
  }, [key]);

  useEffect(() => {
    setGroups(null);
    setError(null);
    setPicking(false);
    setPending(null);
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
  }, [key, load]);

  useEffect(() => {
    const h = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [onClose]);

  const run = async (fn: () => Promise<unknown>, after?: () => void) => {
    setError(null);
    setBusy(true);
    try {
      await fn();
      after?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const pick = (repo: Repo) =>
    run(async () => {
      const plan = await planWorktree(key, repo.path);
      setPending({ repo, plan });
    });

  const confirm = (base: string | null) => {
    if (!pending) return;
    const { repo } = pending;
    return run(
      () => createWorktreeAndStart(key, issue.summary, repo.path, base ?? undefined),
      () => {
        pushRecent(repo.path);
        setPending(null);
        setPicking(false);
        load();
      },
    );
  };

  const existing = (groups ?? []).map((g) => g.repo);
  const showPicker = groups !== null && (groups.length === 0 || picking);

  return (
    <aside className="panel">
      <header className="panel-head">
        <div className="panel-title">
          <span className="panel-key">{key}</span>
          <span className="status-pill">{issue.status}</span>
          <button
            type="button"
            className="link"
            onClick={() => run(() => openInJira(key))}
            disabled={busy}
          >
            ↗ Jira
          </button>
          <button type="button" className="icon" aria-label="Закрыть" onClick={onClose}>
            ✕
          </button>
        </div>
        <div className="panel-summary">{issue.summary}</div>
      </header>

      {error && (
        <div className="panel-error" role="alert">
          <span>{error}</span>
          <button type="button" aria-label="Скрыть" onClick={() => setError(null)}>
            ✕
          </button>
        </div>
      )}

      <div className="panel-body">
        {groups === null && !error && <div className="muted">Загрузка…</div>}

        {groups?.map((g) => (
          <section className="repo-group" key={g.path}>
            <div className="repo-head">
              <span className="repo-name">{g.repo}</span>
              <button
                type="button"
                disabled={busy}
                onClick={() => run(() => startSession(key, issue.summary, g.repo), load)}
              >
                + Новая сессия здесь
              </button>
            </div>
            {g.sessions.map((s) => (
              <div className="session-row" key={s.id}>
                <div className="session-main">
                  <div className="session-title">{s.title ?? s.preview ?? s.id}</div>
                  <div className="session-meta">
                    {[relativeTime(s.last_activity), `${s.user_messages} сообщ.`]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                </div>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => run(() => resumeSession(s.id))}
                >
                  Продолжить
                </button>
              </div>
            ))}
          </section>
        ))}

        {showPicker && !pending && (
          <RepoPicker
            existing={existing}
            disabled={busy}
            onPick={pick}
            onCancel={groups && groups.length > 0 ? () => setPicking(false) : undefined}
            onError={setError}
          />
        )}

        {pending && (
          <ConfirmWorktree
            plan={pending.plan}
            busy={busy}
            onConfirm={confirm}
            onClose={() => setPending(null)}
          />
        )}

        {groups && groups.length > 0 && !picking && !pending && (
          <button
            type="button"
            className="add-repo"
            disabled={busy}
            onClick={() => setPicking(true)}
          >
            + Добавить репозиторий…
          </button>
        )}
      </div>
    </aside>
  );
}
