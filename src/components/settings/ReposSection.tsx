import { useEffect, useRef, useState } from "react";
import { setRepoRoot } from "../../api";
import { homeDir, pickFolder, tildify } from "../../dialog";
import { toApiError } from "../../errors";
import { useSerialSave } from "../../useSerialSave";
import CodeIndexPanel from "./CodeIndexPanel";
import "./ReposSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

const trimSlash = (p: string) => (p.length > 1 ? p.replace(/\/+$/, "") : p);

export function RepoRootPicker({
  root,
  onChange,
  onError,
}: {
  root: string | null;
  onChange: (r: string) => void;
  onError?: (message: string) => void;
}) {
  const latest = useRef(root);
  latest.current = root;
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

  const pick = async () => {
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
    if (current !== null && trimSlash(current) === path) return;
    onChange(path);
  };

  return (
    <div className="rr-item">
      {root === null ? (
        <span className="rr-empty">No folder selected</span>
      ) : (
        <span className="rr-path" title={root}>
          {home ? tildify(root, home) : root}
        </span>
      )}
      <button type="button" className="rr-pick" onClick={() => void pick()}>
        {root === null ? "Choose…" : "Change…"}
      </button>
    </div>
  );
}

/**
 * The repository root, saved on every change; `picker` goes to
 * `RepoRootPicker`, `mark` to `SaveMark` (a folder picker failure shows there
 * too).
 */
export function useRepoRootSave(
  settings: SectionProps["settings"],
  onChanged: SectionProps["onChanged"],
) {
  const [root, setRoot] = useState(settings.repo_root);
  const [pickError, setPickError] = useState<string | null>(null);
  const { submit, status, error } = useSerialSave(async (r: string) => {
    await setRepoRoot(r);
    onChanged({ repo_root: r });
  });

  const onChange = (r: string) => {
    setPickError(null);
    setRoot(r);
    submit(r);
  };

  return {
    status,
    root,
    picker: { root, onChange, onError: setPickError },
    mark: { status, message: error?.message, error: pickError },
  };
}

export default function ReposSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const { picker, mark } = useRepoRootSave(settings, onChanged);
  return (
    <Group footer="jirmux finds git repositories in this folder. Task analysis uses the code index to find the right repos and code.">
      <Row id="repos.root" label="Repository root" highlight={highlight}>
        <RepoRootPicker {...picker} />
        <SaveMark {...mark} />
      </Row>
      <Row id="repos.index" label="Code index" highlight={highlight}>
        <CodeIndexPanel root={settings.repo_root} />
      </Row>
    </Group>
  );
}
