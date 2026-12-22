import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type ChangedFile,
  type Changes,
  type FileDiff,
  type FileStatus,
  getChanges,
  getFileDiff,
  listTaskRepos,
  type Scope,
  type TaskRepo,
} from "../api";
import { byFolder, type Folder, splitPath } from "../diffRows";
import { type ApiError, toApiError } from "../errors";
import { plural } from "../plural";
import { readText, writeText } from "../storedText";
import { useKept } from "../useKept";
import { usePoll } from "../usePoll";
import { useVisible } from "../useVisible";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";
import FileDiffView, { type Jump } from "./FileDiffView";

const POLL_MS = 3_000;
/** A diff with more changed lines waits for a click. */
const LARGE_CHANGE = 3_000;
/** A file with more lines opens with the unchanged ones folded. */
const LONG_FILE = 5_000;

const BRANCH: Scope = { kind: "branch" };
const STATUS: Record<FileStatus, [letter: string, title: string]> = {
  added: ["A", "Added"],
  modified: ["M", "Modified"],
  deleted: ["D", "Deleted"],
  renamed: ["R", "Renamed"],
  untracked: ["?", "New, not in git yet"],
  conflict: ["!", "Has a conflict"],
};

const linesOf = (f: ChangedFile) => (f.added ?? 0) + (f.removed ?? 0);
const isLarge = (f: ChangedFile) =>
  !f.binary && (f.added === null || linesOf(f) > LARGE_CHANGE);

/** Where the reader was in each file; lives as long as the app. */
const scrolls = new Map<string, number>();

function Counts({ added, removed }: { added: number; removed: number }) {
  return (
    <span className="review-counts">
      {added > 0 && <span className="lines-added">+{added}</span>}
      {removed > 0 && <span className="lines-removed">−{removed}</span>}
    </span>
  );
}

/** The task's changes, one repository at a time. */
export default function DiffTab({ taskKey }: { taskKey: string }) {
  const visible = useVisible();
  const { data: repos, error } = usePoll(
    useCallback(() => listTaskRepos(taskKey), [taskKey]),
    POLL_MS,
    { active: visible },
  );
  const [dir, setDir] = useKept<string | null>(`diff-repo:${taskKey}`, null);
  if (!repos)
    return error ? (
      <ErrorBanner message={error.message} />
    ) : (
      <div className="review-note">Loading…</div>
    );
  const repo = repos.find((r) => r.dir === dir) ?? repos[0];
  if (!repo)
    return (
      <div className="review-note">
        No repositories yet: add one in the Chats tab
      </div>
    );
  return (
    <RepoDiff key={repo.path} taskKey={taskKey} repo={repo} visible={visible}>
      <select
        aria-label="Repository"
        value={repo.dir}
        onChange={(e) => setDir(e.target.value)}
      >
        {repos.map((r) => (
          <option key={r.dir}>{r.dir}</option>
        ))}
      </select>
    </RepoDiff>
  );
}

const scopeId = (s: Scope) => (s.kind === "commit" ? s.sha : s.kind);
const scopeOf = (id: string): Scope =>
  id === "branch" || id === "uncommitted"
    ? { kind: id }
    : { kind: "commit", sha: id };

/** A view setting, remembered for all files and tasks. */
function useSetting(name: string): [boolean, () => void] {
  const key = `jirmux.diff.${name}`;
  const [on, setOn] = useState(() => readText(key) === "1");
  return [
    on,
    () => {
      writeText(key, on ? "0" : "1");
      setOn(!on);
    },
  ];
}

interface RepoProps {
  taskKey: string;
  repo: TaskRepo;
  visible: boolean;
  children: ReactNode;
}

function RepoDiff({ taskKey, repo, visible, children }: RepoProps) {
  const [scope, setScope] = useKept<Scope>(`diff-scope:${repo.path}`, BRANCH);
  const baseKey = `jirmux.diff.base:${repo.path}`;
  const [base, setBase] = useState(() => readText(baseKey));
  const [picked, setPicked] = useKept<string | null>(
    `diff-file:${repo.path}`,
    null,
  );
  const [unfolded, setUnfolded] = useKept<string[]>(
    `diff-folders:${repo.path}`,
    [],
  );
  const [split, toggleSplit] = useSetting("split");
  const [folded, toggleFolded] = useSetting("changes-only");

  // An answer says what it is about: one for another scope is not shown.
  const asked = `${scopeId(scope)} ${base ?? ""}`;
  const poll = usePoll(
    async () => ({
      asked,
      changes: await getChanges(taskKey, repo.dir, scope, base),
    }),
    POLL_MS,
    { active: visible },
  );
  const { refresh } = poll;
  const lastAsked = useRef(asked);
  useEffect(() => {
    if (lastAsked.current === asked) return;
    lastAsked.current = asked;
    refresh();
  }, [asked, refresh]);

  const known = poll.data?.changes;
  const changes = poll.data?.asked === asked ? poll.data.changes : null;
  const folders = useMemo(() => byFolder(changes?.files ?? []), [changes]);
  const shown = folders
    .filter((f) => !f.foreign || unfolded.includes(f.dir))
    .flatMap((f) => f.files);
  const file = shown.find((f) => f.path === picked) ?? shown[0];

  const jump = useRef<Jump | null>(null);
  const step = (by: 1 | -1) => {
    const next = shown[file ? shown.indexOf(file) + by : 0];
    if (next) setPicked(next.path);
  };
  const actions: Record<string, () => void> = {
    KeyJ: () => step(1),
    KeyK: () => step(-1),
    BracketRight: () => jump.current?.(1),
    BracketLeft: () => jump.current?.(-1),
    KeyS: toggleSplit,
    KeyC: toggleFolded,
  };
  const keys = useRef(actions);
  keys.current = actions;
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if ((e.target as Element).closest?.("input, textarea, select")) return;
      // By position: the same keys in any layout.
      const action = keys.current[e.code];
      if (!action) return;
      e.preventDefault();
      action();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  const pickBase = (name: string) => {
    writeText(baseKey, name);
    setBase(name);
  };
  const total = (side: "added" | "removed") =>
    changes?.files.reduce((n, f) => n + (f[side] ?? 0), 0) ?? 0;

  return (
    <div className="review">
      <div className="review-bar">
        {children}
        <ScopeSelect scope={scope} known={known} onPick={setScope} />
        {scope.kind === "branch" && known && (
          <label>
            from{" "}
            <select
              aria-label="Base branch"
              value={
                (base && known.bases.includes(base) ? base : known.base) ?? ""
              }
              onChange={(e) => pickBase(e.target.value)}
            >
              {!known.base && <option value="">choose a branch</option>}
              {known.bases.map((b) => (
                <option key={b}>{b}</option>
              ))}
            </select>
          </label>
        )}
        <span className="review-space" />
        {changes && poll.error && <ErrorDot message={poll.error.message} />}
        {changes && (
          <span className="review-total">
            {plural(changes.files.length, "file")}
            {changes.cut && "+"}{" "}
            <Counts added={total("added")} removed={total("removed")} />
          </span>
        )}
        <Toggle
          label="Lines"
          names={["Full file", "Changes"]}
          second={folded}
          onToggle={toggleFolded}
        />
        <Toggle
          label="Layout"
          names={["Unified", "Split"]}
          second={split}
          onToggle={toggleSplit}
        />
      </div>
      {scope.kind === "branch" && changes && !changes.forked && (
        <ErrorBanner
          message={
            changes.base
              ? `${changes.branch} and ${changes.base} have no common commit. Only uncommitted changes are shown: choose another base.`
              : "No base branch found. Only uncommitted changes are shown: choose a base."
          }
        />
      )}
      {!changes && poll.error && <ErrorBanner message={poll.error.message} />}
      {!changes && !poll.error && <div className="review-note">Loading…</div>}
      {changes?.files.length === 0 && (
        <div className="review-note">No changes</div>
      )}
      {changes && changes.files.length > 0 && (
        <div className="review-body">
          <FileList
            folders={folders}
            unfolded={unfolded}
            current={file?.path}
            onPick={setPicked}
            onFold={(dir) =>
              setUnfolded((all) =>
                all.includes(dir)
                  ? all.filter((d) => d !== dir)
                  : [...all, dir],
              )
            }
          />
          <div className="review-file">
            {file && (
              <OpenFile
                // Its own state and scroll position for each.
                key={`${asked} ${file.path}`}
                place={`${repo.path} ${asked} ${file.path}`}
                taskKey={taskKey}
                dir={repo.dir}
                changes={changes}
                file={file}
                split={split}
                folded={folded}
                jump={jump}
              />
            )}
          </div>
        </div>
      )}
    </div>
  );
}

function Toggle({
  label,
  names,
  second,
  onToggle,
}: {
  label: string;
  names: [string, string];
  second: boolean;
  onToggle: () => void;
}) {
  return (
    <fieldset className="seg" aria-label={label}>
      {names.map((name, i) => {
        const on = second === (i === 1);
        return (
          <button
            type="button"
            key={name}
            className={on ? "on" : undefined}
            aria-pressed={on}
            onClick={() => !on && onToggle()}
          >
            {name}
          </button>
        );
      })}
    </fieldset>
  );
}

function ScopeSelect({
  scope,
  known,
  onPick,
}: {
  scope: Scope;
  known: Changes | undefined;
  onPick: (s: Scope) => void;
}) {
  const commits = known?.commits ?? [];
  // Rewritten since it was picked, or not loaded yet.
  const missing =
    scope.kind === "commit" && !commits.some((c) => c.sha === scope.sha);
  return (
    <select
      aria-label="What to show"
      value={scopeId(scope)}
      onChange={(e) => onPick(scopeOf(e.target.value))}
    >
      <option value="branch">Whole branch</option>
      <option value="uncommitted">Uncommitted</option>
      {(commits.length > 0 || missing) && (
        <optgroup label="Commits">
          {missing && (
            <option value={scope.sha}>{scope.sha.slice(0, 8)}</option>
          )}
          {commits.map((c) => (
            <option key={c.sha} value={c.sha}>
              {c.sha.slice(0, 8)} {c.subject}
            </option>
          ))}
        </optgroup>
      )}
    </select>
  );
}

interface ListProps {
  folders: Folder[];
  unfolded: string[];
  current: string | undefined;
  onPick: (path: string) => void;
  onFold: (dir: string) => void;
}

function FileList({ folders, unfolded, current, onPick, onFold }: ListProps) {
  const list = useRef<HTMLElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: when another file is opened with a key
  useEffect(() => {
    list.current
      ?.querySelector('[aria-current="true"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [current]);
  return (
    <nav className="review-list" aria-label="Changed files" ref={list}>
      {folders.map(({ dir, files, foreign }) => {
        const open = !foreign || unfolded.includes(dir);
        return (
          <div key={dir}>
            {foreign ? (
              <button
                type="button"
                className="review-dir"
                aria-expanded={open}
                onClick={() => onFold(dir)}
              >
                {open ? "▾" : "▸"} {dir} · {plural(files.length, "file")}
              </button>
            ) : (
              <div className="review-dir" title={dir}>
                <bdi>{dir}</bdi>
              </div>
            )}
            {open &&
              files.map((f) => {
                const [letter, title] = STATUS[f.status];
                return (
                  <button
                    type="button"
                    key={f.path}
                    className="review-row"
                    aria-current={f.path === current}
                    title={f.path}
                    onClick={() => onPick(f.path)}
                  >
                    <span className={`review-letter ${f.status}`} title={title}>
                      {letter}
                    </span>
                    <span className="review-name">
                      {foreign
                        ? f.path.slice(dir.length)
                        : splitPath(f.path)[1]}
                    </span>
                    <Counts added={f.added ?? 0} removed={f.removed ?? 0} />
                  </button>
                );
              })}
          </div>
        );
      })}
    </nav>
  );
}

interface OpenProps {
  place: string;
  taskKey: string;
  dir: string;
  changes: Changes;
  file: ChangedFile;
  split: boolean;
  folded: boolean;
  jump: React.RefObject<Jump | null>;
}

function OpenFile(p: OpenProps) {
  const { taskKey, dir, changes, file } = p;
  const [agreed, setAgreed] = useState(false);
  const [data, setData] = useState<FileDiff | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const wait = isLarge(file) && !agreed;
  const latest = useRef({ changes, file });
  latest.current = { changes, file };

  // The list is polled; the file is read again only when one of these changes.
  const version = [changes.from, changes.to, file.stamp, file.status].join();
  // biome-ignore lint/correctness/useExhaustiveDependencies: see `version`
  useEffect(() => {
    if (wait) return;
    let current = true;
    const { changes, file } = latest.current;
    getFileDiff(taskKey, dir, changes, file).then(
      (d) => {
        if (!current) return;
        // Same lines: keep the object, so that nothing is drawn again.
        setData((old) =>
          old && JSON.stringify(old) === JSON.stringify(d) ? old : d,
        );
        setError(null);
      },
      (e) => current && setError(toApiError(e)),
    );
    return () => {
      current = false;
    };
  }, [taskKey, dir, version, wait]);

  const long = useMemo(
    () =>
      (data?.diff.hunks.reduce((n, h) => n + h.lines.length, 0) ?? 0) >
      LONG_FILE,
    [data],
  );
  const [whole, setWhole] = useState(false);

  return (
    <>
      <header className="review-path">
        {file.old_path && <span className="muted">{file.old_path} → </span>}
        {file.path}
      </header>
      {error && <ErrorBanner message={error.message} />}
      {wait ? (
        <div className="review-note">
          <p>
            Large diff
            {file.added !== null &&
              `: ${plural(linesOf(file), "changed line")}`}
          </p>
          <button type="button" onClick={() => setAgreed(true)}>
            Show
          </button>
        </div>
      ) : !data ? (
        !error && <div className="review-note">Loading…</div>
      ) : data.binary ? (
        <div className="review-note">Binary file</div>
      ) : (
        <FileDiffView
          diff={data.diff}
          path={file.path}
          split={p.split}
          fold={p.folded || (long && !whole)}
          scroll={scrolls.get(p.place) ?? null}
          onScroll={(top) => void scrolls.set(p.place, top)}
          jump={p.jump}
        >
          <Counts added={file.added ?? 0} removed={file.removed ?? 0} />
          {long && !p.folded && (
            <button
              type="button"
              className="link"
              onClick={() => setWhole(!whole)}
            >
              {whole ? "Long file: show changes only" : "Long file: show all"}
            </button>
          )}
        </FileDiffView>
      )}
    </>
  );
}
