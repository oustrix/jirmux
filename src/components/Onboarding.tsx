import { useEffect, useState } from "react";
import { getSettings } from "../api";
import type { Settings } from "../bindings/Settings";
import { toApiError } from "../errors";
import { createJiraStore } from "../jiraStore";
import "./Onboarding.css";
import { TLS_LABEL, TLS_WARNING, useJiraDraft } from "./settings/JiraSection";
import { RepoRootPicker, useRepoRootSave } from "./settings/ReposSection";
import { SaveMark, Toggle } from "./settings/ui";

const EMPTY: Settings = {
  jira_url: "",
  repo_root: null,
  has_token: false,
  jira_insecure_tls: false,
  bitbucket_url: "",
  bitbucket_insecure_tls: false,
  agent_env: [],
  status_order: [],
  default_status_order: [],
  pipeline: {
    auto: true,
    tasks: 2,
    architects: 2,
    reviews: 1,
    review_tokens: 15,
  },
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
  // Its own store: the wizard outlives every check it starts.
  const [jira] = useState(createJiraStore);
  useEffect(
    () => jira.onPersisted((p) => setSettings((s) => ({ ...s, ...p }))),
    [jira],
  );
  const d = useJiraDraft(settings, jira);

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
  const error = d.state === "error" && d.error ? d.error.message : loadError;
  return (
    <form
      className="ob-step"
      onSubmit={(e) => {
        e.preventDefault();
        d.apply({ force: true });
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
          ref={d.tokenRef}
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
            <span>{TLS_LABEL}</span>
            <Toggle
              checked={d.insecure}
              label={TLS_LABEL}
              onChange={d.setInsecure}
            />
          </div>
          <div className="ob-hint">{TLS_WARNING}</div>
        </div>
      )}
      {d.authRejected && !error && (
        <div className="ob-error err-text">
          The saved token is for another server. Enter a token for this one.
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
  const { status, picker, mark } = useRepoRootSave(settings, onChanged);

  return (
    <div className="ob-step">
      <h1>Where are your repositories?</h1>
      <p className="ob-hint">
        jirmux finds git repositories in this folder. You can change it later in
        Settings.
      </p>
      <RepoRootPicker {...picker} />
      <div className="ob-save">
        <SaveMark {...mark} />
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
