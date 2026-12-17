import { useEffect, useRef, useState } from "react";
import { checkJira, connectJira } from "../../api";
import { type ApiError, toApiError } from "../../errors";
import { useSerialSave } from "../../useSerialSave";
import { Group, Row, type SectionProps, Toggle } from "./ui";
import "./JiraSection.css";

export const TLS_LABEL = "Skip TLS verification";
export const TLS_WARNING =
  "Insecure: the connection to Jira is not protected against interception. Enable only if the certificate is signed by a corporate authority that the system does not trust.";
const AUTH_HINT = "This server rejected the saved token. Enter a token for it.";

type DraftState = "idle" | "checking" | "ok" | "error";

/** The URL as the backend stores it: trimmed, without trailing slashes. */
export const normalizeUrl = (u: string) => u.trim().replace(/\/+$/, "");

type Job = {
  url: string;
  token: string;
  insecure: boolean;
  key: string;
  /** Submission number; only the latest job updates the draft's state. */
  n: number;
  /** Edit count at submission, to tell whether the draft moved on since. */
  edits: number;
};

/** One draft of URL, token and TLS flag, checked together by `connectJira`. */
export function useJiraDraft(
  settings: SectionProps["settings"],
  onChanged?: SectionProps["onChanged"],
) {
  const [url, setUrlRaw] = useState(settings.jira_url);
  const [token, setTokenRaw] = useState("");
  const [insecure, setInsecureRaw] = useState(settings.jira_insecure_tls);
  const [state, setState] = useState<DraftState>("idle");
  const [error, setError] = useState<ApiError | null>(null);
  const [authRejected, setAuthRejected] = useState(false);
  const [tlsSeen, setTlsSeen] = useState(false);
  const tokenRef = useRef<HTMLInputElement>(null);
  const seq = useRef(0);
  const editSeq = useRef(0);
  const onChangedRef = useRef(onChanged);
  onChangedRef.current = onChanged;
  // What the backend holds after the last successful check.
  const saved = useRef({
    url: settings.jira_url,
    insecure: settings.jira_insecure_tls,
  });
  // Key of the latest job while it is queued or running.
  const pendingKey = useRef<string | null>(null);
  // Key of the last bundle that failed, so a blur does not re-run it.
  const failedKey = useRef<string | null>(null);

  const needsToken = !settings.has_token || authRejected;
  const tlsOffered = tlsSeen || insecure;
  const isDirty = (u: string, t: string, ins: boolean) =>
    u !== settings.jira_url || t !== "" || ins !== settings.jira_insecure_tls;
  const dirty = isDirty(normalizeUrl(url), token.trim(), insecure);

  useEffect(() => {
    if (authRejected) tokenRef.current?.focus();
  }, [authRejected]);

  const fail = (err: ApiError) => {
    if (err.code === "tls") setTlsSeen(true);
    setState("error");
    setError(err);
  };

  // Checks run one at a time, in order; a job queued behind a running one is
  // replaced by a newer one, so the backend ends up with the latest request.
  const { submit } = useSerialSave<Job>(async (job) => {
    const latest = () => job.n === seq.current;
    try {
      await connectJira(job.url, job.token || undefined, job.insecure);
      saved.current = { url: job.url, insecure: job.insecure };
      if (failedKey.current === job.key) failedKey.current = null;
      // The backend persisted this bundle, so the settings copy must follow
      // it even when the draft has moved on.
      onChangedRef.current?.({
        jira_url: job.url,
        jira_insecure_tls: job.insecure,
        has_token: true,
      });
      if (!latest()) return;
      pendingKey.current = null;
      setState(editSeq.current === job.edits ? "ok" : "idle");
      setAuthRejected(false);
      setTokenRaw((t) => (t.trim() === job.token ? "" : t));
      setUrlRaw((u) => (normalizeUrl(u) === job.url ? job.url : u));
    } catch (e) {
      failedKey.current = job.key;
      if (!latest()) return;
      pendingKey.current = null;
      const err = toApiError(e);
      if (
        err.code === "auth" &&
        job.token === "" &&
        job.url !== saved.current.url
      ) {
        setAuthRejected(true);
        setState("idle");
      } else {
        fail(err);
      }
    }
  });

  /** Marks a new request as the latest; only its result updates the state. */
  const begin = () => {
    setState("checking");
    setError(null);
    return ++seq.current;
  };

  const edited = () => {
    editSeq.current++;
    setState((s) => (s === "ok" ? "idle" : s));
  };
  const setUrl = (v: string) => {
    edited();
    setAuthRejected(false);
    setUrlRaw(v);
  };
  const setToken = (v: string) => {
    edited();
    setTokenRaw(v);
  };
  const setInsecure = (v: boolean) => {
    edited();
    setInsecureRaw(v);
  };

  /**
   * Checks and saves the draft. `blur` skips a bundle that already failed
   * unchanged; `force` checks even when nothing changed.
   */
  const apply = (over?: {
    insecure?: boolean;
    force?: boolean;
    blur?: boolean;
  }) => {
    const nextUrl = normalizeUrl(url);
    const nextToken = token.trim();
    const nextInsecure = over?.insecure ?? insecure;
    if (!isDirty(nextUrl, nextToken, nextInsecure) && !over?.force) return;
    if (!/^https?:\/\/\S+/i.test(nextUrl)) {
      setState("error");
      setError({
        code: "error",
        message: "Jira URL must start with http:// or https://",
      });
      return;
    }
    if (!settings.has_token && nextToken === "") {
      setState("error");
      setError({ code: "error", message: "Enter a token (PAT)" });
      return;
    }
    if (authRejected && nextToken === "" && nextUrl !== settings.jira_url) {
      return;
    }
    const key = JSON.stringify([nextUrl, nextToken, nextInsecure]);
    if (over?.blur && key === failedKey.current) return;
    if (pendingKey.current === key) return;
    pendingKey.current = key;
    const edits = editSeq.current;
    submit({
      url: nextUrl,
      token: nextToken,
      insecure: nextInsecure,
      key,
      n: begin(),
      edits,
    });
  };

  /**
   * Re-checks the saved values, ignoring the draft. It persists nothing, so
   * it runs outside the apply queue; the backend orders it after a connect
   * in progress.
   */
  const test = async () => {
    pendingKey.current = null;
    const n = begin();
    try {
      await checkJira();
      if (n === seq.current) setState("ok");
    } catch (e) {
      if (n === seq.current) fail(toApiError(e));
    }
  };

  const revert = () => {
    if (state === "checking") return;
    setUrlRaw(settings.jira_url);
    setTokenRaw("");
    setInsecureRaw(settings.jira_insecure_tls);
    setState("idle");
    setError(null);
    setAuthRejected(false);
    setTlsSeen(false);
  };

  return {
    url,
    setUrl,
    token,
    setToken,
    insecure,
    setInsecure,
    apply,
    test,
    revert,
    state,
    error,
    needsToken,
    authRejected,
    tlsOffered,
    dirty,
    tokenRef,
  };
}

// Keeps focus in the field: its blur would re-run the check.
const keepFocus = (e: React.MouseEvent) => e.preventDefault();

function statusText(d: ReturnType<typeof useJiraDraft>) {
  if (d.state === "checking") return "Checking…";
  if (d.state === "error" && d.error) return d.error.message;
  if (d.authRejected) return AUTH_HINT;
  if (d.state === "ok") return "Connected";
  return null;
}

export default function JiraSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const d = useJiraDraft(settings, onChanged);
  const [replacing, setReplacing] = useState(false);
  const showToken = d.needsToken || replacing;

  useEffect(() => {
    if (d.state === "ok") setReplacing(false);
  }, [d.state]);

  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key === "Enter") d.apply();
  };

  const status = statusText(d);
  const failed = d.state === "error" && d.error;

  return (
    <Group>
      <Row id="jira.url" label="Server URL" highlight={highlight}>
        <input
          className="st-jira-input"
          aria-label="Server URL"
          value={d.url}
          placeholder="https://jira.example.com"
          onChange={(e) => d.setUrl(e.target.value)}
          onBlur={() => d.apply({ blur: true })}
          onKeyDown={onEnter}
        />
      </Row>
      <Row id="jira.token" label="Personal access token" highlight={highlight}>
        {showToken ? (
          <input
            ref={d.tokenRef}
            className="st-jira-input"
            type="password"
            aria-label="Token"
            value={d.token}
            placeholder={
              d.authRejected
                ? "Enter a new token"
                : settings.has_token
                  ? "Stored in Keychain"
                  : "Paste your token"
            }
            onChange={(e) => d.setToken(e.target.value)}
            onBlur={() => d.apply({ blur: true })}
            onKeyDown={onEnter}
          />
        ) : (
          <>
            <span className="st-hint">Stored in Keychain</span>
            <button type="button" onClick={() => setReplacing(true)}>
              Replace…
            </button>
          </>
        )}
      </Row>
      <Row
        id="jira.tls"
        label={TLS_LABEL}
        hint={d.tlsOffered ? TLS_WARNING : undefined}
        highlight={highlight}
      >
        <Toggle
          checked={d.insecure}
          label={TLS_LABEL}
          onChange={(v) => {
            d.setInsecure(v);
            d.apply({ insecure: v });
          }}
        />
      </Row>
      <Row id="jira.status" label="Connection" highlight={highlight}>
        {status && (
          <span className={`st-jira-status${failed ? " err-text" : ""}`}>
            {status}
          </span>
        )}
        {(d.state === "error" || d.dirty || replacing) && (
          <button
            type="button"
            disabled={d.state === "checking"}
            onMouseDown={keepFocus}
            onClick={() => {
              d.revert();
              setReplacing(false);
            }}
          >
            Revert
          </button>
        )}
        <button
          type="button"
          disabled={d.state === "checking"}
          onMouseDown={keepFocus}
          onClick={() => void d.test()}
        >
          Test
        </button>
      </Row>
    </Group>
  );
}
