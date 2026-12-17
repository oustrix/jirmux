import { useEffect, useRef, useState } from "react";
import { connectJira } from "../../api";
import { type ApiError, toApiError } from "../../errors";
import { Group, Row, type SectionProps, Toggle } from "./ui";
import "./JiraSection.css";

export const TLS_WARNING =
  "Insecure: the connection to Jira is not protected against interception. Enable only if the certificate is signed by a corporate authority that the system does not trust.";
const AUTH_HINT = "This server rejected the saved token. Enter a token for it.";

type DraftState = "idle" | "checking" | "ok" | "error";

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
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const onChangedRef = useRef(onChanged);
  onChangedRef.current = onChanged;
  const inflight = useRef<string | null>(null);

  const needsToken = !settings.has_token || authRejected;
  const tlsOffered = tlsSeen || insecure;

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

  const run = async (
    nextUrl: string,
    nextToken: string,
    nextInsecure: boolean,
  ) => {
    const key = JSON.stringify([nextUrl, nextToken, nextInsecure]);
    if (inflight.current === key) return;
    inflight.current = key;
    const mine = ++seq.current;
    const editsAtStart = editSeq.current;
    setState("checking");
    setError(null);
    try {
      await connectJira(nextUrl, nextToken || undefined, nextInsecure);
      // The backend persisted this bundle, so the settings copy must follow
      // it even when the draft has moved on.
      onChangedRef.current?.({
        ...settingsRef.current,
        jira_url: nextUrl,
        jira_insecure_tls: nextInsecure,
        has_token: true,
      });
      if (mine !== seq.current) return;
      const unchanged = editSeq.current === editsAtStart;
      setState(unchanged ? "ok" : "idle");
      setAuthRejected(false);
      setTokenRaw((t) => (t.trim() === nextToken ? "" : t));
    } catch (e) {
      if (mine !== seq.current) return;
      const err = toApiError(e);
      if (err.code === "tls") setTlsSeen(true);
      if (
        err.code === "auth" &&
        nextToken === "" &&
        nextUrl !== settings.jira_url
      ) {
        setAuthRejected(true);
        setState("idle");
      } else {
        setState("error");
        setError(err);
      }
    } finally {
      if (inflight.current === key) inflight.current = null;
    }
  };

  const apply = async (over?: { insecure?: boolean; force?: boolean }) => {
    const nextUrl = url.trim();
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
    await run(nextUrl, nextToken, nextInsecure);
  };

  /** Re-checks the saved values, ignoring the draft. */
  const test = async () => {
    const mine = ++seq.current;
    setState("checking");
    setError(null);
    try {
      await connectJira(
        settings.jira_url,
        undefined,
        settings.jira_insecure_tls,
      );
      if (mine === seq.current) setState("ok");
    } catch (e) {
      if (mine !== seq.current) return;
      const err = toApiError(e);
      if (err.code === "tls") setTlsSeen(true);
      setState("error");
      setError(err);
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
    if (e.key === "Enter") void d.apply();
  };

  const dirty =
    d.url.trim() !== settings.jira_url ||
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
            onBlur={() => void d.apply()}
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
                settings.has_token ? "Stored in Keychain" : "Paste your token"
              }
              onChange={(e) => d.setToken(e.target.value)}
              onBlur={() => void d.apply()}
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
              void d.apply({ insecure: v });
            }}
          />
        </Row>
        <Row id="jira.status" label="Connection" highlight={highlight}>
          {status}
          {(d.state === "error" || dirty || replacing) && (
            <button
              type="button"
              disabled={d.state === "checking"}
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
            onClick={() => void d.test()}
          >
            Test
          </button>
        </Row>
      </Group>
    </>
  );
}
