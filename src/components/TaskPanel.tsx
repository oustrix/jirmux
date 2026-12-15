import { useCallback, useEffect, useRef, useState } from "react";
import {
  createWorktreeAndStart,
  getTaskSessions,
  type Issue,
  openInJira,
  planWorktree,
  type Repo,
  type RepoSessions,
  refreshSessions,
  resumeSession,
  startSession,
  type WorktreePlan,
} from "../api";
import { toApiError } from "../errors";
import { pushRecent } from "../recentRepos";
import { relativeTime } from "../time";
import { useSessionsChanged } from "../useSessionsChanged";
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
  const [loading, setLoading] = useState(true);
  const [picking, setPicking] = useState(false);
  const [pending, setPending] = useState<{
    repo: Repo;
    plan: WorktreePlan;
  } | null>(null);

  const alive = useRef(true);
  const reqId = useRef(0);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const load = useCallback(() => {
    const id = ++reqId.current;
    setLoading(true);
    getTaskSessions(key)
      .then((g) => alive.current && id === reqId.current && setGroups(g))
      .catch(
        (e) =>
          alive.current &&
          id === reqId.current &&
          setError(toApiError(e).message),
      )
      .finally(
        () => alive.current && id === reqId.current && setLoading(false),
      );
  }, [key]);

  useEffect(() => {
    // Explicit rescan on open; the watcher keeps the index fresh afterwards.
    refreshSessions()
      .catch(() => {})
      .finally(load);
  }, [load]);
  useSessionsChanged(load);

  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (pending) setPending(null);
      else if (picking && groups && groups.length > 0) setPicking(false);
      else onClose();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [onClose, pending, picking, groups]);

  const run = async (fn: () => Promise<unknown>, after?: () => void) => {
    setError(null);
    setBusy(true);
    try {
      await fn();
      if (alive.current) after?.();
    } catch (e) {
      if (alive.current) setError(toApiError(e).message);
    } finally {
      if (alive.current) setBusy(false);
    }
  };

  const pick = (repo: Repo) =>
    run(async () => {
      const plan = await planWorktree(key, repo.path);
      if (alive.current) setPending({ repo, plan });
    });

  const confirm = (base: string | null) => {
    if (!pending) return;
    const { repo, plan } = pending;
    return run(
      async () => {
        try {
          await createWorktreeAndStart(
            key,
            issue.summary,
            repo.path,
            base ?? undefined,
            plan,
          );
        } catch (e) {
          if (toApiError(e).code === "plan_changed") {
            // Plan changed under us: re-plan and re-show the dialog.
            const fresh = await planWorktree(key, repo.path);
            if (alive.current) setPending({ repo, plan: fresh });
          } else if (alive.current) {
            // The worktree may have been created before the launch failed.
            setPending(null);
            load();
          }
          throw e;
        }
      },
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
          <button
            type="button"
            className="icon"
            aria-label="Close"
            onClick={onClose}
          >
            ✕
          </button>
        </div>
        <div className="panel-summary">{issue.summary}</div>
      </header>

      {error && (
        <div className="panel-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            aria-label="Dismiss"
            onClick={() => setError(null)}
          >
            ✕
          </button>
        </div>
      )}

      <div className="panel-body">
        {groups === null && loading && <div className="muted">Loading…</div>}
        {groups === null && !loading && (
          <button
            type="button"
            onClick={() => {
              setError(null);
              load();
            }}
          >
            Retry
          </button>
        )}

        {groups?.map((g) => (
          <section className="repo-group" key={g.path}>
            <div className="repo-head">
              <span className="repo-name">{g.repo}</span>
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  run(() => startSession(key, issue.summary, g.repo), load)
                }
              >
                + New session here
              </button>
            </div>
            {g.sessions.map((s) => (
              <div className="session-row" key={s.id}>
                <div className="session-main">
                  <div className="session-title">
                    {s.title ?? s.preview ?? s.id}
                  </div>
                  <div className="session-meta">
                    {[relativeTime(s.last_activity), `${s.user_messages} msg`]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                </div>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => run(() => resumeSession(s.id))}
                >
                  Resume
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
            onCancel={
              groups && groups.length > 0 ? () => setPicking(false) : undefined
            }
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
            + Add repository…
          </button>
        )}
      </div>
    </aside>
  );
}
