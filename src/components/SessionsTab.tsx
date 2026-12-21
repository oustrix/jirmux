import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type AnalysisState,
  createWorktreeAndStart,
  getAnalysisState,
  getTaskSessions,
  type Issue,
  onAnalysisProgress,
  planWorktree,
  type Repo,
  type RepoSessions,
  resumeSession,
  startSession,
  type WorktreePlan,
} from "../api";
import { toApiError } from "../errors";
import { pushRecent } from "../recentRepos";
import { relativeTime } from "../time";
import { useSessionsChanged } from "../useSessionsChanged";
import { useTauriEvent } from "../useTauriEvent";
import ConfirmWorktree from "./ConfirmWorktree";
import ErrorBanner from "./ErrorBanner";
import RepoPicker from "./RepoPicker";

interface Props {
  issue: Issue;
}

export default function SessionsTab({ issue }: Props) {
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

  // The analysis's repositories, shown even when it is outdated: an old
  // hint beats none. Best-effort: without it the picker works as before.
  // A progress event carries the whole state and wins over a slower load.
  const [analysis, setAnalysis] = useState<AnalysisState | null>(null);
  const heard = useRef(false);
  useEffect(() => {
    let cancelled = false;
    heard.current = false;
    setAnalysis(null);
    getAnalysisState(key)
      .then((s) => !cancelled && !heard.current && setAnalysis(s))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [key]);
  useTauriEvent(onAnalysisProgress, (s) => {
    if (s.key !== key) return;
    heard.current = true;
    setAnalysis(s);
  });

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

  useEffect(load, [load]);
  useSessionsChanged(load);

  // What Escape closes here, a swipe must not leave behind.
  const pickerOpen = picking && groups !== null && groups.length > 0;

  // Escape closes an open dialog here; otherwise it is left to TaskView
  // (go back to the board). Capture phase: runs before TaskView's listener
  // however often either one re-subscribes. Layout effect: a passive one runs
  // after the dialog is on screen, and an Escape in between would miss it.
  useLayoutEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if (pending) setPending(null);
      else if (pickerOpen) setPicking(false);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [pending, pickerOpen]);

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

  const existing = useMemo(() => (groups ?? []).map((g) => g.repo), [groups]);
  const showPicker = groups !== null && (groups.length === 0 || picking);

  return (
    <>
      {error && (
        <ErrorBanner message={error} onDismiss={() => setError(null)} />
      )}

      <div
        className="sessions-body"
        data-no-swipe={pending || pickerOpen ? "" : undefined}
      >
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
            suggested={analysis?.repos}
            outdated={analysis?.outdated}
            disabled={busy}
            onPick={pick}
            onCancel={pickerOpen ? () => setPicking(false) : undefined}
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
    </>
  );
}
