import { useEffect, useRef, useState } from "react";
import {
  type CodeIndexStatus,
  getCodeIndexStatus,
  indexCodeRepos,
  onCodeIndexProgress,
  openUrl,
} from "../../api";
import { toApiError } from "../../errors";
import { useTauriEvent } from "../../useTauriEvent";

const INSTALL_URL = "https://github.com/DeusData/codebase-memory-mcp";

type Indexing = { done: number; total: number };

type Kind = "ok" | "warn" | "info";
const MARK: Record<Kind, string> = { ok: "✓", warn: "⚠", info: "ⓘ" };

function Check({ kind, children }: { kind: Kind; children: React.ReactNode }) {
  return (
    <div>
      <span className={`ci-${kind}`}>{MARK[kind]}</span> {children}
    </div>
  );
}

const okOrWarn = (ok: boolean): Kind => (ok ? "ok" : "warn");

function Cmd({ children }: { children: string }) {
  return <code className="ci-cmd">{children}</code>;
}

/**
 * Whether codebase-memory-mcp is installed, wired into Claude Code and has
 * indexed the repositories of `root`; indexes the missing ones on request.
 */
export default function CodeIndexPanel({ root }: { root: string | null }) {
  const [status, setStatus] = useState<CodeIndexStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [indexing, setIndexing] = useState<Indexing | null>(null);
  const [failed, setFailed] = useState<string[]>([]);
  const loadSeq = useRef(0);

  const load = async () => {
    const seq = ++loadSeq.current;
    try {
      const s = await getCodeIndexStatus();
      if (seq !== loadSeq.current) return;
      setStatus(s);
      setError(null);
    } catch (e) {
      if (seq !== loadSeq.current) return;
      setError(toApiError(e).message);
    }
  };

  // Progress of any pass, including one started before this panel mounted;
  // the last event of a pass refreshes the status.
  useTauriEvent(onCodeIndexProgress, (p) => {
    setIndexing({ done: p.done, total: p.total });
    if (p.error) {
      const line = `Failed: ${p.repo} — ${p.error}`;
      setFailed((f) => [...f, line]);
    }
    // Busy until the fresh status lands, so the stale list cannot be resent.
    if (p.done >= p.total) void load().finally(() => setIndexing(null));
  });

  // biome-ignore lint/correctness/useExhaustiveDependencies: reload on root change only
  useEffect(() => {
    setStatus(null);
    setError(null);
    setIndexing(null);
    if (root !== null) void load();
    return () => {
      loadSeq.current++;
    };
  }, [root]);

  if (root === null)
    return (
      <div className="ci-panel ci-muted">
        Choose a repository root to check the code index
      </div>
    );
  if (!status)
    return (
      <div className="ci-panel">
        {error ? (
          <span className="err-text">{error}</span>
        ) : (
          <span className="ci-muted">Checking…</span>
        )}
      </div>
    );

  if (!status.binary)
    return (
      <div className="ci-panel">
        <Check kind="warn">codebase-memory-mcp is not installed</Check>
        <div className="ci-hint">
          Install it, then run <Cmd>codebase-memory-mcp install</Cmd> ·{" "}
          <button
            type="button"
            className="rr-pick"
            onClick={() =>
              void openUrl(INSTALL_URL).catch((e) =>
                setError(toApiError(e).message),
              )
            }
          >
            Installation guide
          </button>
        </div>
        {error && <div className="err-text">{error}</div>}
      </div>
    );

  const repos = status.repos;
  const missing = repos.filter((r) => !r.indexed).map((r) => r.name);
  const onFeature = repos.filter(
    (r) =>
      r.indexed &&
      r.indexed_branch !== null &&
      r.default_branch !== null &&
      r.indexed_branch !== r.default_branch,
  );
  const wired = status.mcp && status.skill && status.agents && status.hooks;
  const busy = indexing !== null || status.indexing;

  const indexMissing = async () => {
    setFailed([]);
    setError(null);
    setIndexing({ done: 0, total: missing.length });
    try {
      // The pass's last progress event reloads the status and clears `indexing`.
      await indexCodeRepos(missing);
    } catch (e) {
      setError(toApiError(e).message);
      setIndexing(null);
    }
  };

  return (
    <div className="ci-panel">
      {status.projects_error === null && (
        <div className="ci-summary">
          {missing.length === 0 ? (
            <Check kind="ok">{`All ${repos.length} repositories indexed`}</Check>
          ) : (
            <Check kind="warn">
              {`${repos.length - missing.length} of ${repos.length} repositories indexed`}
            </Check>
          )}
        </div>
      )}
      <Check kind="ok">{`codebase-memory-mcp ${status.binary.version}`}</Check>
      <Check kind={okOrWarn(status.mcp)}>
        MCP server registered in Claude Code
      </Check>
      <Check kind={okOrWarn(status.skill && status.agents)}>
        Skill and agents
      </Check>
      <Check kind={okOrWarn(status.hooks)}>Hooks</Check>
      {!wired && (
        <div className="ci-hint">
          Run <Cmd>codebase-memory-mcp install</Cmd>
        </div>
      )}
      {status.daemon ? (
        <Check kind="ok">Daemon running</Check>
      ) : (
        <>
          <Check kind="info">Daemon not running</Check>
          <div className="ci-hint">
            Start it with <Cmd>codebase-memory-mcp daemon start</Cmd>
          </div>
        </>
      )}
      {status.projects_error !== null ? (
        <Check kind="warn">
          {`Could not read the index: ${status.projects_error}`}
        </Check>
      ) : (
        missing.length > 0 && (
          <div className="ci-missing">
            <Check kind="warn">{`Not indexed: ${missing.join(", ")}`}</Check>
            <button
              type="button"
              disabled={busy}
              onClick={() => void indexMissing()}
            >
              Index missing
            </button>
          </div>
        )
      )}
      {busy && (
        <div className="ci-muted">
          {indexing === null
            ? "Indexing in progress…"
            : indexing.done === 0
              ? `Indexing ${indexing.total} repositories…`
              : `Indexed ${indexing.done} of ${indexing.total}…`}
        </div>
      )}
      {failed.map((f) => (
        <div key={f} className="err-text">
          {f}
        </div>
      ))}
      {onFeature.length > 0 && (
        <div
          title={onFeature
            .map((r) => `${r.name}: ${r.indexed_branch}`)
            .join("\n")}
        >
          <Check kind="info">
            {`${onFeature.length} indexed on a feature branch, not the default one`}
          </Check>
        </div>
      )}
      {error && <div className="err-text">{error}</div>}
    </div>
  );
}
