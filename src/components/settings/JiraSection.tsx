import {
  useContext,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { ApiError } from "../../errors";
import { type JiraStore, JiraStoreContext } from "../../jiraStore";
import { Group, Row, type SectionProps, Toggle } from "./ui";
import "./connection.css";

export const TLS_LABEL = "Skip TLS verification";
export const TLS_WARNING =
  "Insecure: the connection to Jira is not protected against interception. Enable only if the certificate is signed by a corporate authority that the system does not trust.";
const AUTH_HINT =
  "The saved token is for another server. Enter a token for this one.";

/** The URL as the backend stores it: trimmed, without trailing slashes. */
export const normalizeUrl = (u: string) => u.trim().replace(/\/+$/, "");

/**
 * One draft of URL, token and TLS flag, checked together through `store`.
 * The queue and the check's outcome live in the store, so a draft mounted
 * while a check runs shows it and queues behind it. A field the user has not
 * edited shows the latest pending apply, else `settings`, and so follows
 * values persisted after mount.
 */
export function useJiraDraft(
  settings: SectionProps["settings"],
  store: JiraStore,
) {
  const view = useSyncExternalStore(store.subscribe, store.getView);
  // null: not edited here.
  const [urlEdit, setUrlEdit] = useState<string | null>(null);
  const [token, setTokenRaw] = useState("");
  const [insecureEdit, setInsecureEdit] = useState<boolean | null>(null);
  // A draft rejected before it reached the queue. Its error is shown over
  // the store's only while the draft is still the one rejected.
  const [rejected, setRejected] = useState<{
    draft: string;
    error: ApiError;
  } | null>(null);
  const tokenRef = useRef<HTMLInputElement>(null);

  const url = urlEdit ?? view.pending?.url ?? settings.jira_url;
  const insecure =
    insecureEdit ?? view.pending?.insecure ?? settings.jira_insecure_tls;
  const draftKey = (u: string, t: string, ins: boolean) =>
    JSON.stringify([normalizeUrl(u), t.trim(), ins]);
  const localError =
    rejected?.draft === draftKey(url, token, insecure) ? rejected.error : null;
  const state = localError ? "error" : view.status;
  const error = localError ?? view.error;
  const { authRejected } = view;
  const needsToken = !settings.has_token || authRejected;
  const tlsOffered = view.tlsSeen || insecure;
  const isDirty = (u: string, t: string, ins: boolean) =>
    u !== settings.jira_url || t !== "" || ins !== settings.jira_insecure_tls;
  const dirty = isDirty(normalizeUrl(url), token.trim(), insecure);

  useEffect(() => {
    if (authRejected) tokenRef.current?.focus();
  }, [authRejected]);

  // The latest request succeeded: edits it carried are now the saved values.
  useEffect(
    () =>
      store.onApplied((req) => {
        setTokenRaw((t) => (t.trim() === req.token ? "" : t));
        setUrlEdit((u) =>
          u !== null && normalizeUrl(u) === req.url ? null : u,
        );
        setInsecureEdit((i) => (i === req.insecure ? null : i));
      }),
    [store],
  );

  const setUrl = (v: string) => {
    store.edited({ url: true });
    setUrlEdit(v);
  };
  const setToken = (v: string) => {
    store.edited();
    setTokenRaw(v);
  };
  const setInsecure = (v: boolean) => {
    store.edited();
    setInsecureEdit(v);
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
    const reject = (message: string) =>
      setRejected({
        draft: draftKey(nextUrl, nextToken, nextInsecure),
        error: { code: "error", message },
      });
    if (!/^https?:\/\/\S+/i.test(nextUrl)) {
      reject("Jira URL must start with http:// or https://");
      return;
    }
    if (!settings.has_token && nextToken === "") {
      reject("Enter a token (PAT)");
      return;
    }
    if (authRejected && nextToken === "" && nextUrl !== settings.jira_url) {
      return;
    }
    const req = {
      url: nextUrl,
      token: nextToken,
      insecure: nextInsecure,
      savedUrl: settings.jira_url,
    };
    if (store.apply(req, { skipIfFailed: over?.blur })) setRejected(null);
  };

  const test = async () => {
    setRejected(null);
    await store.test();
  };

  const revert = () => {
    if (state === "checking") return;
    setUrlEdit(null);
    setTokenRaw("");
    setInsecureEdit(null);
    setRejected(null);
    store.revert();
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

/**
 * Jira settings. The fields it saves reach the screen through the store's
 * `onPersisted`, not `onChanged`: the store outlives the section.
 */
export default function JiraSection({ settings, highlight }: SectionProps) {
  const store = useContext(JiraStoreContext);
  if (!store) throw new Error("JiraSection needs a JiraStoreContext");
  const d = useJiraDraft(settings, store);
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
          className="st-conn-input"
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
            className="st-conn-input"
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
          <span className={`st-conn-status${failed ? " err-text" : ""}`}>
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
