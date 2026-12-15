import { useEffect, useState } from "react";
import { getSettings, saveSettings, type Settings as SettingsDto } from "../api";
import { toApiError } from "../errors";
import AboutBlock from "./AboutBlock";
import type { useUpdater } from "../useUpdater";

interface Props {
  onSaved: () => void;
  onClose?: () => void;
  updater: ReturnType<typeof useUpdater>;
}

export default function Settings({ onSaved, onClose, updater }: Props) {
  const [initial, setInitial] = useState<SettingsDto | null>(null);
  const [jiraUrl, setJiraUrl] = useState("");
  const [roots, setRoots] = useState<string[]>([]);
  const [token, setToken] = useState("");
  const [insecureTls, setInsecureTls] = useState(false);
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
        });
      });
    return () => {
      alive = false;
    };
  }, []);

  const setRoot = (i: number, v: string) =>
    setRoots((r) => r.map((x, j) => (j === i ? v : x)));

  const hasToken = initial?.has_token ?? false;

  const save = async () => {
    const url = jiraUrl.trim();
    if (!/^https?:\/\/\S+/i.test(url)) {
      setError("URL Jira должен начинаться с http:// или https://");
      return;
    }
    if (!hasToken && token.trim() === "") {
      setError("Укажите токен (PAT)");
      return;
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
      );
      onSaved();
    } catch (e) {
      setError(toApiError(e).message);
    } finally {
      setSaving(false);
    }
  };

  if (!initial) return <div className="placeholder">Загрузка…</div>;

  return (
    <div className="settings">
      <h2>Настройки</h2>
      <label>
        URL Jira
        <input
          value={jiraUrl}
          placeholder="https://jira.example.com"
          onChange={(e) => setJiraUrl(e.target.value)}
        />
      </label>
      <label>
        Токен (PAT)
        <input
          type="password"
          value={token}
          placeholder={hasToken ? "сохранён в Keychain" : ""}
          onChange={(e) => setToken(e.target.value)}
        />
      </label>
      <label className="settings-check">
        <input
          type="checkbox"
          checked={insecureTls}
          onChange={(e) => setInsecureTls(e.target.checked)}
        />
        Не проверять TLS-сертификат Jira
      </label>
      {insecureTls && (
        <div className="hint warn">
          Небезопасно: соединение с Jira не защищено от подмены. Включайте, только если
          сертификат подписан корпоративным центром, которому система не доверяет.
        </div>
      )}
      <div className="settings-roots">
        <span>Корни репозиториев</span>
        {roots.map((r, i) => (
          <div className="settings-root" key={i}>
            <input value={r} onChange={(e) => setRoot(i, e.target.value)} />
            <button onClick={() => setRoots((rs) => rs.filter((_, j) => j !== i))}>
              Удалить
            </button>
          </div>
        ))}
        <button onClick={() => setRoots((rs) => [...rs, ""])}>Добавить</button>
      </div>
      {error && <div className="err-text">{error}</div>}
      <AboutBlock updater={updater} />
      <div className="settings-actions">
        {onClose && (
          <button onClick={onClose} disabled={saving}>
            Отмена
          </button>
        )}
        <button className="primary" onClick={save} disabled={saving}>
          Сохранить
        </button>
      </div>
    </div>
  );
}
