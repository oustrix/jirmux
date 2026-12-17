import { useEffect, useRef, useState } from "react";
import { getSettings, setRepoRoots } from "../api";
import type { Settings } from "../bindings/Settings";
import { toApiError } from "../errors";
import { useSerialSave } from "../useSerialSave";
import "./Onboarding.css";
import { TLS_WARNING, useJiraDraft } from "./settings/JiraSection";
import { RepoRootsList } from "./settings/ReposSection";
import { SaveMark } from "./settings/ui";

const EMPTY: Settings = {
  jira_url: "",
  repo_roots: [],
  has_token: false,
  jira_insecure_tls: false,
  agent_env: [],
  status_order: [],
  default_status_order: [],
};

export default function Onboarding({ onDone }: { onDone: () => void }) {
  const [initial, setInitial] = useState<Settings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    getSettings()
      .then((s) => alive && setInitial(s))
      .catch((e) => {
        if (!alive) return;
        setLoadError(toApiError(e).message);
        setInitial(EMPTY);
      });
    return () => {
      alive = false;
    };
  }, []);

  if (!initial) {
    return (
      <div className="ob">
        <div className="ob-card">Loading…</div>
      </div>
    );
  }
  return <Wizard initial={initial} loadError={loadError} onDone={onDone} />;
}

function Wizard({
  initial,
  loadError,
  onDone,
}: {
  initial: Settings;
  loadError: string | null;
  onDone: () => void;
}) {
  const [settings, setSettings] = useState(initial);
  const [step, setStep] = useState<1 | 2>(1);
  const merge = (patch: Partial<Settings>) =>
    setSettings((s) => ({ ...s, ...patch }));
  const d = useJiraDraft(settings, merge);

  useEffect(() => {
    if (d.state === "ok") setStep(2);
  }, [d.state]);

  return (
    <div className="ob">
      <div className="ob-card">
        <div className="ob-dots" aria-hidden="true">
          <span className={`ob-dot${step === 1 ? " on" : " done"}`} />
          <span className="ob-line" />
          <span className={`ob-dot${step === 2 ? " on" : ""}`} />
        </div>
        {step === 1 ? (
          <ConnectStep d={d} loadError={loadError} />
        ) : (
          <ReposStep settings={settings} onChanged={merge} onDone={onDone} />
        )}
      </div>
    </div>
  );
}

function ConnectStep({
  d,
  loadError,
}: {
  d: ReturnType<typeof useJiraDraft>;
  loadError: string | null;
}) {
  const checking = d.state === "checking";
  const tokenRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (d.authRejected) tokenRef.current?.focus();
  }, [d.authRejected]);
  const error = d.state === "error" && d.error ? d.error.message : loadError;
  return (
    <form
      className="ob-step"
      onSubmit={(e) => {
        e.preventDefault();
        void d.apply({ force: true });
      }}
    >
      <h1>Connect to Jira</h1>
      <label className="ob-field">
        <span>Server URL</span>
        <input
          aria-label="Server URL"
          value={d.url}
          placeholder="https://jira.example.com"
          onChange={(e) => d.setUrl(e.target.value)}
        />
      </label>
      <label className="ob-field">
        <span>Personal access token</span>
        <input
          ref={tokenRef}
          type="password"
          aria-label="Token"
          value={d.token}
          placeholder="Paste your token"
          onChange={(e) => d.setToken(e.target.value)}
        />
        <span className="ob-hint">
          Create one in Jira: Profile → Personal Access Tokens
        </span>
      </label>
      {d.tlsOffered && (
        <div className="ob-tls">
          <div className="ob-tls-head">
            <span>Skip TLS verification</span>
            <button
              type="button"
              role="switch"
              aria-checked={d.insecure}
              aria-label="Skip TLS verification"
              className={`st-toggle${d.insecure ? " on" : ""}`}
              onClick={() => d.setInsecure(!d.insecure)}
            >
              <span className="st-knob" />
            </button>
          </div>
          <div className="ob-hint">{TLS_WARNING}</div>
        </div>
      )}
      {d.authRejected && !error && (
        <div className="ob-error err-text">
          Jira rejected the token. Enter a valid token.
        </div>
      )}
      {error && <div className="ob-error err-text">{error}</div>}
      <div className="ob-actions">
        <button type="submit" className="primary" disabled={checking}>
          {checking ? "Connecting…" : "Connect"}
        </button>
      </div>
    </form>
  );
}

function ReposStep({
  settings,
  onChanged,
  onDone,
}: {
  settings: Settings;
  onChanged: (patch: Partial<Settings>) => void;
  onDone: () => void;
}) {
  const [roots, setRoots] = useState(settings.repo_roots);
  const [pickError, setPickError] = useState<string | null>(null);
  const { submit, status, error } = useSerialSave(async (r: string[]) => {
    await setRepoRoots(r);
    onChanged({ repo_roots: r });
  });

  const change = (r: string[]) => {
    setPickError(null);
    setRoots(r);
    submit(r);
  };

  return (
    <div className="ob-step">
      <h1>Where are your repositories?</h1>
      <p className="ob-hint">
        jirmux searches these folders for git repositories. You can change this
        later in Settings.
      </p>
      <RepoRootsList roots={roots} onChange={change} onError={setPickError} />
      <div className="ob-save">
        {pickError ? (
          <span className="st-save err-text">{pickError}</span>
        ) : (
          <SaveMark status={status} message={error?.message} />
        )}
      </div>
      <div className="ob-actions">
        <button type="button" onClick={onDone}>
          Skip
        </button>
        <button
          type="button"
          className="primary"
          disabled={status === "saving"}
          onClick={onDone}
        >
          Open board
        </button>
      </div>
    </div>
  );
}
