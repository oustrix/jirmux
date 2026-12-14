import { useEffect, useState } from "react";
import { getSettings, saveSettings } from "../api";

interface Props {
  onSaved: () => void;
  onClose?: () => void;
}

export default function Settings({ onSaved, onClose }: Props) {
  const [loaded, setLoaded] = useState(false);
  const [jiraUrl, setJiraUrl] = useState("");
  const [roots, setRoots] = useState<string[]>([]);
  const [token, setToken] = useState("");
  const [hasToken, setHasToken] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    getSettings()
      .then((s) => {
        if (!alive) return;
        setJiraUrl(s.jira_url);
        setRoots(s.repo_roots);
        setHasToken(s.has_token);
        setLoaded(true);
      })
      .catch((e) => {
        if (!alive) return;
        setError(String(e));
        setLoaded(true);
      });
    return () => {
      alive = false;
    };
  }, []);

  const setRoot = (i: number, v: string) =>
    setRoots((r) => r.map((x, j) => (j === i ? v : x)));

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
      );
      onSaved();
    } catch (e) {
      setError(String(e));
      setSaving(false);
    }
  };

  if (!loaded) return <div className="placeholder">Загрузка…</div>;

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
