import { createContext } from "react";
import { checkJira, connectJira } from "./api";
import type { Settings } from "./bindings/Settings";
import { type ApiError, toApiError } from "./errors";
import { createSerialQueue } from "./useSerialSave";

export type JiraStatus = "idle" | "checking" | "ok" | "error";

/** What every Jira form sharing the store shows. */
export type JiraView = {
  status: JiraStatus;
  error: ApiError | null;
  /** The URL changed and the saved token is not sent there: a new one is
   * needed. */
  authRejected: boolean;
  /** A TLS error was seen, so the "skip verification" toggle is offered. */
  tlsSeen: boolean;
  /**
   * URL and TLS flag of the latest apply while it is queued, running or
   * failed; null once it succeeded, the draft was reverted, or it failed
   * carrying a new token (a form mounted later has no token draft, so it
   * would send the URL without one). A form mounted meanwhile
   * shows these instead of the saved values.
   */
  pending: { url: string; insecure: boolean } | null;
};

/** The settings fields a successful apply persisted. */
export type JiraPatch = Pick<
  Settings,
  "jira_url" | "jira_insecure_tls" | "has_token"
>;

export type JiraRequest = {
  url: string;
  /** Empty: keep the saved token. */
  token: string;
  insecure: boolean;
  /** The URL the backend holds as far as the caller knows. */
  savedUrl: string;
};

type Job = JiraRequest & { edits: number };

/** Jobs that would send the same request share a key. */
const jobKey = (j: Job) => JSON.stringify([j.url, j.token, j.insecure]);

const IDLE: JiraView = {
  status: "idle",
  error: null,
  authRejected: false,
  tlsSeen: false,
  pending: null,
};

/**
 * The Jira apply queue and its outcome, kept apart from any form so that it
 * outlives one: a form mounted while a check runs shows "Checking…" and then
 * its result, and later applies queue behind it. Checks run one at a time;
 * a job queued behind a running one is replaced by a newer one, so the
 * backend ends up with the latest request. Only the latest request (job or
 * Test) sets the status.
 *
 * The outcome of a finished check lasts one visit: `revert()` and
 * `endVisit()` drop it (status, error, auth and TLS flags, the failed
 * draft; with the error gone, blur no longer skips the failed bundle). A
 * check still running when the visit ends keeps its draft, and its outcome
 * is kept for the next visit, which has not seen it yet.
 */
export function createJiraStore() {
  let view = IDLE;
  // Edits made in any form; a success that the draft moved on from is not
  // reported as "Connected".
  let edits = 0;
  let persisted: JiraPatch | null = null;
  let persistedSinceIdle = false;
  const viewListeners = new Set<() => void>();
  const persistListeners = new Set<(p: JiraPatch) => void>();
  const appliedListeners = new Set<(r: JiraRequest) => void>();
  const settleListeners = new Set<
    (s: { persisted: boolean; error: ApiError | null }) => void
  >();

  const set = (patch: Partial<JiraView>) => {
    view = { ...view, ...patch };
    for (const l of viewListeners) l();
  };
  const fail = (error: ApiError) =>
    set({
      status: "error",
      error,
      tlsSeen: view.tlsSeen || error.code === "tls",
    });
  const listen =
    <L>(ls: Set<L>) =>
    (l: L) => {
      ls.add(l);
      return () => {
        ls.delete(l);
      };
    };

  const queue = createSerialQueue<Job>(
    async (job, { isLatest }) => {
      try {
        await connectJira(job.url, job.token || undefined, job.insecure);
      } catch (e) {
        if (isLatest()) {
          const err = toApiError(e);
          const savedUrl = persisted?.jira_url ?? job.savedUrl;
          if (err.code === "auth" && job.token === "" && job.url !== savedUrl) {
            set({ authRejected: true, status: "idle", error: null });
          } else {
            fail(err);
          }
          if (job.token !== "") set({ pending: null });
        }
        // Rethrown so the queue records the failure: blur skips this bundle.
        throw e;
      }
      persisted = {
        jira_url: job.url,
        jira_insecure_tls: job.insecure,
        has_token: true,
      };
      persistedSinceIdle = true;
      // The backend persisted this bundle, so settings copies must follow it
      // even when the draft has moved on.
      for (const l of persistListeners) l(persisted);
      const p = view.pending;
      const done = p?.url === job.url && p.insecure === job.insecure;
      if (!isLatest()) {
        if (done) set({ pending: null });
        return;
      }
      set({
        status: edits === job.edits ? "ok" : "idle",
        authRejected: false,
        pending: done ? null : p,
      });
      for (const l of appliedListeners) l(job);
    },
    {
      key: jobKey,
      onSettled: (error) => {
        const s = { persisted: persistedSinceIdle, error };
        persistedSinceIdle = false;
        for (const l of settleListeners) l(s);
      },
    },
  );

  return {
    getView: () => view,
    subscribe: listen(viewListeners),
    /** Every bundle the backend persisted, superseded ones included. */
    onPersisted: listen(persistListeners),
    /** The latest request succeeded: drafts drop what it sent. */
    onApplied: listen(appliedListeners),
    /**
     * The queue ran dry: whether anything was persisted since it last did,
     * and the last request's failure.
     */
    onSettled: listen(settleListeners),
    /** What the last successful apply persisted, if any. */
    persisted: () => persisted,

    /** Queues a check-and-save; false when skipped as a repeat. */
    apply(req: JiraRequest, opts?: { skipIfFailed?: boolean }) {
      // Only a failure still on screen makes a blur skip its bundle: once it
      // is reverted, forgotten at the end of a visit or replaced by a Test's
      // outcome, a blur sends the draft again.
      const skipIfFailed = opts?.skipIfFailed && view.status === "error";
      if (!queue.submit({ ...req, edits }, { skipIfFailed })) return false;
      set({
        status: "checking",
        error: null,
        pending: { url: req.url, insecure: req.insecure },
      });
      return true;
    },

    /**
     * Re-checks the saved values, ignoring drafts. It persists nothing, so
     * it runs outside the apply queue; the backend orders it after a connect
     * in progress.
     */
    async test() {
      const isLatest = queue.supersede();
      // Whatever this Test shows is not the failed bundle's outcome.
      queue.forgetFailed();
      set({ status: "checking", error: null });
      try {
        await checkJira();
        if (isLatest()) set({ status: "ok" });
      } catch (e) {
        if (isLatest()) fail(toApiError(e));
      }
    },

    /**
     * A draft changed: "Connected" no longer describes it, and the new URL
     * may be the one the saved token is for.
     */
    edited({ url }: { url?: boolean } = {}) {
      edits++;
      if (view.status === "ok") set({ status: "idle" });
      if (url && view.authRejected) set({ authRejected: false });
    },

    /** Forgets the draft's outcome; a check in progress keeps its status. */
    revert() {
      const base = { authRejected: false, tlsSeen: false, pending: null };
      set(view.status === "checking" ? base : { ...IDLE, ...base });
    },

    /**
     * The screen showing this store closed: what it showed is forgotten. A
     * check still running keeps "Checking…" and its draft, so the next
     * visit shows it and then its outcome.
     */
    endVisit() {
      set(
        view.status === "checking"
          ? { authRejected: false, tlsSeen: false }
          : IDLE,
      );
    },
  };
}

export type JiraStore = ReturnType<typeof createJiraStore>;

/** The store the settings screen's Jira section works with. */
export const JiraStoreContext = createContext<JiraStore | null>(null);
