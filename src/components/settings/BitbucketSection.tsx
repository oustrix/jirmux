import { useState } from "react";
import { connectBitbucket, disconnectBitbucket } from "../../api";
import { toApiError } from "../../errors";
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
  const [url, setUrl] = useState(saved);
  const [token, setToken] = useState("");
  const [insecure, setInsecure] = useState(settings.bitbucket_insecure_tls);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const typed = normalizeUrl(url);
  // The saved token is for the saved address only.
  const stored = saved !== "" && typed === saved;
  const run = async (job: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await job();
      setToken("");
    } catch (e) {
      setError(toApiError(e).message);
    }
    setBusy(false);
  };
  const connect = () =>
    run(async () => {
      await connectBitbucket(typed, token.trim(), insecure);
      onChanged({ bitbucket_url: typed, bitbucket_insecure_tls: insecure });
    });
  const disconnect = () =>
    run(async () => {
      await disconnectBitbucket();
      setUrl("");
      setInsecure(false);
      onChanged({ bitbucket_url: "", bitbucket_insecure_tls: false });
    });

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
