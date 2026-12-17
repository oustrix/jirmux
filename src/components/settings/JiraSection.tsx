import { useEffect, useRef, useState } from "react";
import { connectJira } from "../../api";
import { type ApiError, toApiError } from "../../errors";
import { useSerialSave } from "../../useSerialSave";
import { Group, Row, type SectionProps, Toggle } from "./ui";
import "./JiraSection.css";

export const TLS_WARNING =
  "Insecure: the connection to Jira is not protected against interception. Enable only if the certificate is signed by a corporate authority that the system does not trust.";
const AUTH_HINT = "This server rejected the saved token. Enter a token for it.";

type DraftState = "idle" | "checking" | "ok" | "error";

/** The URL as the backend stores it: trimmed, without trailing slashes. */
export const normalizeUrl = (u: string) => u.trim().replace(/\/+$/, "");

type Job = {
  /** `test` re-checks the saved values as they are when it runs. */
  kind: "apply" | "test";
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

  // Checks run one at a time, in order; a job queued behind a running one is
  // replaced by a newer one, so the backend ends up with the latest request.
  const { submit } = useSerialSave<Job>(async (job) => {
    const isApply = job.kind === "apply";
    const target = isApply ? job : { ...saved.current, token: "" };
    const latest = () => job.n === seq.current;
    try {
      await connectJira(target.url, target.token || undefined, target.insecure);
      saved.current = { url: target.url, insecure: target.insecure };
      if (isApply) {
        if (failedKey.current === job.key) failedKey.current = null;
        // The backend persisted this bundle, so the settings copy must
        // follow it even when the draft has moved on.
        onChangedRef.current?.({
          jira_url: target.url,
          jira_insecure_tls: target.insecure,
          has_token: true,
        });
      }
      if (!latest()) return;
      pendingKey.current = null;
      if (!isApply) {
        setState("ok");
        return;
      }
      setState(editSeq.current === job.edits ? "ok" : "idle");
      setAuthRejected(false);
      setTokenRaw((t) => (t.trim() === target.token ? "" : t));
      setUrlRaw((u) => (normalizeUrl(u) === target.url ? target.url : u));
    } catch (e) {
      if (isApply) failedKey.current = job.key;
      if (!latest()) return;
      pendingKey.current = null;
      const err = toApiError(e);
      if (err.code === "tls") setTlsSeen(true);
      if (
        isApply &&
        err.code === "auth" &&
        target.token === "" &&
        target.url !== saved.current.url
      ) {
        setAuthRejected(true);
        setState("idle");
      } else {
        setState("error");
        setError(err);
      }
    }
  });

  const enqueue = (job: Omit<Job, "n" | "edits">) => {
    if (pendingKey.current === job.key) return;
    pendingKey.current = job.key;
    setState("checking");
    setError(null);
    submit({ ...job, n: ++seq.current, edits: editSeq.current });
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
    const dirty =
      nextUrl !== settings.jira_url ||
      nextToken !== "" ||
      nextInsecure !== settings.jira_insecure_tls;
    if (!dirty && !over?.force) return;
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
    enqueue({
      kind: "apply",
      url: nextUrl,
      token: nextToken,
      insecure: nextInsecure,
      key,
    });
  };

  /** Re-checks the saved values, ignoring the draft. */
  const test = () =>
    enqueue({ kind: "test", url: "", token: "", insecure: false, key: "test" });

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
  };
}

export default function JiraSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const d = useJiraDraft(settings, onChanged);
  const [replacing, setReplacing] = useState(false);
  const tokenRef = useRef<HTMLInputElement>(null);
  const showToken = d.needsToken || replacing;

  useEffect(() => {
    if (d.authRejected) tokenRef.current?.focus();
  }, [d.authRejected]);

  useEffect(() => {
    if (d.state === "ok") setReplacing(false);
  }, [d.state]);

  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key === "Enter") d.apply();
  };

  const dirty =
    normalizeUrl(d.url) !== settings.jira_url ||
    d.insecure !== settings.jira_insecure_tls ||
    d.token !== "";

  let status: React.ReactNode = null;
  if (d.state === "checking") {
    status = <span className="st-jira-status">Checking…</span>;
  } else if (d.state === "error" && d.error) {
    status = <span className="st-jira-status err-text">{d.error.message}</span>;
  } else if (d.authRejected) {
    status = <span className="st-jira-status">{AUTH_HINT}</span>;
  } else if (d.state === "ok") {
    status = <span className="st-jira-status">Connected</span>;
  }

  return (
    <>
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
        <Row
          id="jira.token"
          label="Personal access token"
          highlight={highlight}
        >
          {showToken ? (
            <input
              ref={tokenRef}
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
          label="Skip TLS verification"
          hint={d.tlsOffered ? TLS_WARNING : undefined}
          highlight={highlight}
        >
          <Toggle
            checked={d.insecure}
            label="Skip TLS verification"
            onChange={(v) => {
              d.setInsecure(v);
              d.apply({ insecure: v });
            }}
          />
        </Row>
        <Row id="jira.status" label="Connection" highlight={highlight}>
          {status}
          {(d.state === "error" || dirty || replacing) && (
            <button
              type="button"
              disabled={d.state === "checking"}
              // Keep focus in the field: its blur would re-run the check.
              onMouseDown={(e) => e.preventDefault()}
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
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => d.test()}
          >
            Test
          </button>
        </Row>
      </Group>
    </>
  );
}
