import { useEffect, useRef, useState } from "react";
import { connectBitbucket, disconnectBitbucket, getSettings } from "../../api";
import { useWork } from "../../useWork";
import { normalizeUrl, TLS_LABEL } from "./JiraSection";
import { Group, Row, type SectionProps, Toggle } from "./ui";
import "./connection.css";

const TLS_WARNING =
  "Insecure: the connection to Bitbucket, with the token in it, is not protected against interception.";

/** Nothing is saved before Connect: the server has to take the token first. */
export default function BitbucketSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const saved = settings.bitbucket_url;
  // null: not edited here.
  const [urlEdit, setUrl] = useState<string | null>(null);
  const [insecureEdit, setInsecure] = useState<boolean | null>(null);
  const [token, setToken] = useState("");
  const url = urlEdit ?? saved;
  const insecure = insecureEdit ?? settings.bitbucket_insecure_tls;
  // A check goes on when the settings are closed; opened again, they show it.
  const work = useWork("bitbucket-connect", () => {});
  const { busy } = work;
  const error = work.error?.message ?? null;

  const typed = normalizeUrl(url);
  // The saved token is for the saved address only.
  const stored = saved !== "" && typed === saved;
  const connect = () =>
    work.run(() => connectBitbucket(typed, token.trim(), insecure));
  const disconnect = () => work.run(disconnectBitbucket);

  const now = useRef({ work, onChanged });
  now.current = { work, onChanged };
  const wasBusy = useRef(busy);
  useEffect(() => {
    const ended = wasBusy.current && !busy;
    wasBusy.current = busy;
    if (!ended) return;
    getSettings().then(
      ({ bitbucket_url, bitbucket_insecure_tls }) => {
        now.current.onChanged({ bitbucket_url, bitbucket_insecure_tls });
        if (now.current.work.error) return;
        setUrl(null);
        setInsecure(null);
        setToken("");
      },
      () => {},
    );
  }, [busy]);
  // An error was seen once the settings are left.
  useEffect(
    () => () => {
      if (!now.current.work.busy) now.current.work.dismiss();
    },
    [],
  );

  const ready = !busy && typed !== "" && (stored || token.trim() !== "");
  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && ready) void connect();
  };
  const status = busy
    ? "Checking…"
    : (error ?? (saved ? "Connected" : "Not connected"));
  return (
    <Group footer="Used to show and create pull requests. Create the token in Bitbucket: Manage account → HTTP access tokens, with the permission to write to repositories.">
      <Row id="bitbucket.url" label="Server URL" highlight={highlight}>
        <input
          className="st-conn-input"
          aria-label="Bitbucket URL"
          value={url}
          placeholder="https://bitbucket.example.com"
          disabled={busy}
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={onEnter}
        />
      </Row>
      <Row id="bitbucket.token" label="HTTP access token" highlight={highlight}>
        <input
          className="st-conn-input"
          type="password"
          aria-label="Bitbucket token"
          value={token}
          placeholder={stored ? "Stored in Keychain" : "Paste your token"}
          disabled={busy}
          onChange={(e) => setToken(e.target.value)}
          onKeyDown={onEnter}
        />
      </Row>
      <Row
        id="bitbucket.tls"
        label={TLS_LABEL}
        hint={insecure ? TLS_WARNING : undefined}
        highlight={highlight}
      >
        <Toggle
          checked={insecure}
          label={`${TLS_LABEL} for Bitbucket`}
          onChange={(v) => !busy && setInsecure(v)}
        />
      </Row>
      <Row id="bitbucket.status" label="Connection" highlight={highlight}>
        <span
          className={`st-conn-status${!busy && error ? " err-text" : ""}`}
          role="status"
        >
          {status}
        </span>
        {saved && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void disconnect()}
          >
            Disconnect
          </button>
        )}
        <button type="button" disabled={!ready} onClick={() => void connect()}>
          Connect
        </button>
      </Row>
    </Group>
  );
}
