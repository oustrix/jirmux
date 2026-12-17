import { useEffect, useRef, useState } from "react";
import {
  type CodeIndexStatus,
  getCodeIndexStatus,
  indexCodeRepos,
  onCodeIndexProgress,
  openUrl,
} from "../../api";
import { toApiError } from "../../errors";

const INSTALL_URL = "https://github.com/DeusData/codebase-memory-mcp";

type Indexing = { done: number; total: number };

function Check({
  ok,
  info,
  children,
}: {
  ok: boolean;
  info?: boolean;
  children: React.ReactNode;
}) {
  const mark = ok ? "✓" : info ? "ⓘ" : "⚠";
  const cls = ok ? "ci-ok" : info ? "ci-info" : "ci-warn";
  return (
    <div className="ci-check">
      <span className={cls}>{mark}</span> {children}
    </div>
  );
}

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
  /** This panel started the running pass and reloads when its call returns. */
  const ownPass = useRef(false);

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

  // Progress of any pass, including one started before this panel mounted:
  // a pass that ends while nobody awaits it still refreshes the status.
  // biome-ignore lint/correctness/useExhaustiveDependencies: subscribe once
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    onCodeIndexProgress((p) => {
      setIndexing({ done: p.done, total: p.total });
      if (p.error) {
        const line = `Failed: ${p.repo} — ${p.error}`;
        setFailed((f) => [...f, line]);
      }
      if (p.done >= p.total && !ownPass.current) {
        setIndexing(null);
        void load();
      }
    })
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: reload on root change only
  useEffect(() => {
    setStatus(null);
    setError(null);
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
        <Check ok={false}>codebase-memory-mcp is not installed</Check>
        <div className="ci-hint">
          Install it, then run <Cmd>codebase-memory-mcp install</Cmd> ·{" "}
          <button
            type="button"
            className="ci-link"
            onClick={() => void openUrl(INSTALL_URL).catch(() => {})}
          >
            Installation guide
          </button>
        </div>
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
    ownPass.current = true;
    try {
      await indexCodeRepos(missing);
      await load();
    } catch (e) {
      setError(toApiError(e).message);
    } finally {
      ownPass.current = false;
      setIndexing(null);
    }
  };

  return (
    <div className="ci-panel">
      {status.projects_error === null && (
        <div className="ci-summary">
          {missing.length === 0 ? (
            <Check ok>{`All ${repos.length} repositories indexed`}</Check>
          ) : (
            <Check ok={false}>
              {`${repos.length - missing.length} of ${repos.length} repositories indexed`}
            </Check>
          )}
        </div>
      )}
      <Check ok>{`codebase-memory-mcp ${status.binary.version}`}</Check>
      <Check ok={status.mcp}>MCP server registered in Claude Code</Check>
      <Check ok={status.skill && status.agents}>Skill and agents</Check>
      <Check ok={status.hooks}>Hooks</Check>
      {!wired && (
        <div className="ci-hint">
          Run <Cmd>codebase-memory-mcp install</Cmd>
        </div>
      )}
      {status.daemon ? (
        <Check ok>Daemon running</Check>
      ) : (
        <>
          <Check ok={false} info>
            Daemon not running
          </Check>
          <div className="ci-hint">
            Start it with <Cmd>codebase-memory-mcp daemon start</Cmd>
          </div>
        </>
      )}
      {status.projects_error !== null ? (
        <Check ok={false}>
          {`Could not read the index: ${status.projects_error}`}
        </Check>
      ) : (
        missing.length > 0 && (
          <div className="ci-missing">
            <Check ok={false}>{`Not indexed: ${missing.join(", ")}`}</Check>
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
      {indexing === null && status.indexing && (
        <div className="ci-muted">Indexing in progress…</div>
      )}
      {indexing && (
        <div className="ci-muted">
          {indexing.done === 0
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
          <Check ok={false} info>
            {`${onFeature.length} indexed on a feature branch, not the default one`}
          </Check>
        </div>
      )}
      {error && <div className="err-text">{error}</div>}
    </div>
  );
}
