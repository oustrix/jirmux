import { useEffect, useRef, useState } from "react";
import { setRepoRoots } from "../../api";
import { homeDir, pickFolder, tildify } from "../../dialog";
import { toApiError } from "../../errors";
import { useSerialSave } from "../../useSerialSave";
import "./ReposSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

const trimSlash = (p: string) => (p.length > 1 ? p.replace(/\/+$/, "") : p);

export function RepoRootsList({
  roots,
  onChange,
  onError,
}: {
  roots: string[];
  onChange: (r: string[]) => void;
  onError?: (message: string) => void;
}) {
  const latest = useRef(roots);
  latest.current = roots;
  const [home, setHome] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    homeDir()
      .then((h) => alive && setHome(h))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const add = async () => {
    let picked: string | null;
    try {
      picked = await pickFolder();
    } catch (e) {
      onError?.(toApiError(e).message);
      return;
    }
    if (!picked) return;
    const path = trimSlash(picked);
    const current = latest.current;
    if (current.some((r) => trimSlash(r) === path)) return;
    onChange([...current, path]);
  };

  return (
    <div className="rr-list">
      {roots.length === 0 && <div className="rr-empty">No folders added</div>}
      {roots.map((r) => (
        <div className="rr-item" key={r}>
          <span className="rr-path" title={r}>
            {home ? tildify(r, home) : r}
          </span>
          <button
            type="button"
            className="rr-remove"
            aria-label={`Remove ${r}`}
            onClick={() => onChange(roots.filter((x) => x !== r))}
          >
            ✕
          </button>
        </div>
      ))}
      <button type="button" className="rr-add" onClick={() => void add()}>
        + Add folder…
      </button>
    </div>
  );
}

export default function ReposSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const [roots, setRoots] = useState(settings.repo_roots);
  const [pickError, setPickError] = useState<string | null>(null);
  const { submit, status, error } = useSerialSave(async (r: string[]) => {
    await setRepoRoots(r);
    onChanged({ ...settings, repo_roots: r });
  });

  const change = (r: string[]) => {
    setPickError(null);
    setRoots(r);
    submit(r);
  };

  return (
    <Group footer="jirmux searches these folders for git repositories.">
      <Row id="repos.roots" label="Repository roots" highlight={highlight}>
        <RepoRootsList roots={roots} onChange={change} onError={setPickError} />
        {pickError ? (
          <span className="st-save err-text">{pickError}</span>
        ) : (
          <SaveMark status={status} message={error?.message} />
        )}
      </Row>
    </Group>
  );
}
