import { useEffect, useState } from "react";
import {
  type EnvVar,
  getSettings,
  type Settings as SettingsDto,
  saveSettings,
} from "../api";
import { toApiError } from "../errors";
import type { useUpdater } from "../useUpdater";
import AboutBlock from "./AboutBlock";

interface Props {
  onSaved: () => void;
  onClose?: () => void;
  updater: ReturnType<typeof useUpdater>;
}

export default function Settings({ onSaved, onClose, updater }: Props) {
  const [initial, setInitial] = useState<SettingsDto | null>(null);
  const [jiraUrl, setJiraUrl] = useState("");
  const [roots, setRoots] = useState<string[]>([]);
  const [env, setEnv] = useState<EnvVar[]>([]);
  const [token, setToken] = useState("");
  const [insecureTls, setInsecureTls] = useState(false);
  const [statusOrder, setStatusOrder] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    getSettings()
      .then((s) => {
        if (!alive) return;
        setJiraUrl(s.jira_url);
        setRoots(s.repo_roots);
        setInsecureTls(s.jira_insecure_tls);
        setEnv(s.agent_env);
        setStatusOrder(s.status_order.join("\n"));
        setInitial(s);
      })
      .catch((e) => {
        if (!alive) return;
        setError(toApiError(e).message);
        setInitial({
          jira_url: "",
          repo_roots: [],
          has_token: false,
          jira_insecure_tls: false,
          agent_env: [],
          status_order: [],
          default_status_order: [],
        });
      });
    return () => {
      alive = false;
    };
  }, []);

  const setRoot = (i: number, v: string) =>
    setRoots((r) => r.map((x, j) => (j === i ? v : x)));

  const setEnvField = (i: number, field: keyof EnvVar, v: string) =>
    setEnv((r) => r.map((x, j) => (j === i ? { ...x, [field]: v } : x)));

  const hasToken = initial?.has_token ?? false;

  const save = async () => {
    const url = jiraUrl.trim();
    if (!/^https?:\/\/\S+/i.test(url)) {
      setError("Jira URL must start with http:// or https://");
      return;
    }
    if (!hasToken && token.trim() === "") {
      setError("Enter a token (PAT)");
      return;
    }
    const cleanEnv: EnvVar[] = [];
    for (const v of env) {
      const name = v.name.trim();
      if (name === "") continue;
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
        setError(`Invalid environment variable name: ${name}`);
        return;
      }
      if (cleanEnv.some((x) => x.name === name)) {
        setError(`Duplicate environment variable: ${name}`);
        return;
      }
      cleanEnv.push({ name, value: v.value });
    }
    setSaving(true);
    setError(null);
    try {
      const t = token.trim();
      await saveSettings(
        url,
        roots.map((r) => r.trim()).filter((r) => r !== ""),
        t === "" ? undefined : t,
        insecureTls,
        cleanEnv,
        statusOrder
          .split("\n")
          .map((l) => l.trim())
          .filter((l) => l !== ""),
      );
      onSaved();
    } catch (e) {
      setError(toApiError(e).message);
    } finally {
      setSaving(false);
    }
  };

  if (!initial) return <div className="placeholder">Loading…</div>;

  return (
    <div className="settings">
      <h2>Settings</h2>
      <label>
        Jira URL
        <input
          value={jiraUrl}
          placeholder="https://jira.example.com"
          onChange={(e) => setJiraUrl(e.target.value)}
        />
      </label>
      <label>
        Token (PAT)
        <input
          type="password"
          value={token}
          placeholder={hasToken ? "saved in Keychain" : ""}
          onChange={(e) => setToken(e.target.value)}
        />
      </label>
      <label className="settings-check">
        <input
          type="checkbox"
          checked={insecureTls}
          onChange={(e) => setInsecureTls(e.target.checked)}
        />
        Skip Jira TLS certificate verification
      </label>
      {insecureTls && (
        <div className="hint warn">
          Insecure: the connection to Jira is not protected against
          interception. Enable only if the certificate is signed by a corporate
          authority that the system does not trust.
        </div>
      )}
      <div className="settings-roots">
        <span>Repository roots</span>
        {roots.map((r, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: rows are edited in place; a content key would remount the input on every keystroke
          <div className="settings-root" key={i}>
            <input value={r} onChange={(e) => setRoot(i, e.target.value)} />
            <button
              type="button"
              onClick={() => setRoots((rs) => rs.filter((_, j) => j !== i))}
            >
              Remove
            </button>
          </div>
        ))}
        <button type="button" onClick={() => setRoots((rs) => [...rs, ""])}>
          Add
        </button>
      </div>
      <div className="settings-roots">
        <span>Agent environment</span>
        {env.map((v, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: rows are edited in place; a content key would remount the input on every keystroke
          <div className="settings-root" key={i}>
            <input
              aria-label={`Variable name ${i + 1}`}
              value={v.name}
              placeholder="NAME"
              onChange={(e) => setEnvField(i, "name", e.target.value)}
            />
            <input
              aria-label={`Variable value ${i + 1}`}
              value={v.value}
              placeholder="value"
              onChange={(e) => setEnvField(i, "value", e.target.value)}
            />
            <button
              type="button"
              onClick={() => setEnv((rs) => rs.filter((_, j) => j !== i))}
            >
              Remove
            </button>
          </div>
        ))}
        <button
          type="button"
          onClick={() => setEnv((rs) => [...rs, { name: "", value: "" }])}
        >
          Add variable
        </button>
        <div className="hint">
          Applied to new and resumed agent sessions. Values are used literally
          ($VAR is not expanded) and stored in plain text.
        </div>
      </div>
      <div className="settings-roots">
        <label htmlFor="status-order">Column order</label>
        <textarea
          id="status-order"
          rows={6}
          value={statusOrder}
          onChange={(e) => setStatusOrder(e.target.value)}
        />
        <button
          type="button"
          onClick={() =>
            setStatusOrder(initial.default_status_order.join("\n"))
          }
        >
          Reset to default
        </button>
        <div className="hint">
          One status per line, case-insensitive; a line also matches statuses
          that contain it (progress matches In Progress). Columns stay grouped
          as To Do, In Progress and Done in Jira; inside a group listed statuses
          come first, in this order.
        </div>
      </div>
      {error && <div className="err-text">{error}</div>}
      <AboutBlock updater={updater} />
      <div className="settings-actions">
        {onClose && (
          <button type="button" onClick={onClose} disabled={saving}>
            Cancel
          </button>
        )}
        <button
          type="button"
          className="primary"
          onClick={save}
          disabled={saving}
        >
          Save
        </button>
      </div>
    </div>
  );
}
