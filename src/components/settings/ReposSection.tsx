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

/**
 * Repository roots saved on every change; `list` goes to `RepoRootsList`,
 * `mark` to `SaveMark` (a folder picker failure shows there too).
 */
export function useRepoRootsSave(
  settings: SectionProps["settings"],
  onChanged: SectionProps["onChanged"],
) {
  const [roots, setRoots] = useState(settings.repo_roots);
  const [pickError, setPickError] = useState<string | null>(null);
  const { submit, status, error } = useSerialSave(async (r: string[]) => {
    await setRepoRoots(r);
    onChanged({ repo_roots: r });
  });

  const onChange = (r: string[]) => {
    setPickError(null);
    setRoots(r);
    submit(r);
  };

  return {
    status,
    list: { roots, onChange, onError: setPickError },
    mark: { status, message: error?.message, error: pickError },
  };
}

export default function ReposSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const { list, mark } = useRepoRootsSave(settings, onChanged);
  return (
    <Group footer="jirmux searches these folders for git repositories.">
      <Row id="repos.roots" label="Repository roots" highlight={highlight}>
        <RepoRootsList {...list} />
        <SaveMark {...mark} />
      </Row>
    </Group>
  );
}
