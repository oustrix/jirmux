import { useEffect, useState } from "react";
import { setRepoRoots } from "../../api";
import { homeDir, pickFolder, tildify } from "../../dialog";
import { useSerialSave } from "../../useSerialSave";
import "./ReposSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

export function RepoRootsList({
  roots,
  onChange,
}: {
  roots: string[];
  onChange: (r: string[]) => void;
}) {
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
    const picked = await pickFolder();
    if (!picked || roots.includes(picked)) return;
    onChange([...roots, picked]);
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
  const { submit, status, error } = useSerialSave(async (r: string[]) => {
    await setRepoRoots(r);
    onChanged({ ...settings, repo_roots: r });
  });

  const change = (r: string[]) => {
    setRoots(r);
    submit(r);
  };

  return (
    <Group footer="jirmux searches these folders for git repositories.">
      <Row id="repos.roots" label="Repository roots" highlight={highlight}>
        <RepoRootsList roots={roots} onChange={change} />
        <SaveMark status={status} message={error?.message} />
      </Row>
    </Group>
  );
}
