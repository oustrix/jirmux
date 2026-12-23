import {
  memo,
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
  type Issue,
  listTaskRepos,
  type Scope,
  type TaskRepo,
} from "../api";
import {
  foldersKey,
  noteKey,
  openedKey,
  pickedKey,
  readBase,
  repoKey,
  scopeKey,
  wantedKey,
  writeBase,
} from "../diffPlace";
import { byFolder, type Folder, splitPath } from "../diffRows";
import { type ApiError, toApiError } from "../errors";
import { plural } from "../plural";
import {
  type Anchor,
  type Comment,
  closeEditor,
  inScope,
  placeOf,
  type Review,
  removeComments,
  withDraft,
} from "../review";
import { readText, writeText } from "../storedText";
import { useKept } from "../useKept";
import { useKeys } from "../useKeys";
import { usePoll } from "../usePoll";
import { useReview } from "../useReview";
import { useViewed } from "../useViewed";
import { useVisible } from "../useVisible";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";
import FileDiffView, { type Place } from "./FileDiffView";
import LineCounts from "./LineCounts";
import ReviewBar from "./ReviewBar";
import ReviewNote, { type FileReview } from "./ReviewNote";

const POLL_MS = 3_000;
/** A diff with more changed lines waits for a click. */
const LARGE_CHANGE = 3_000;
/** A file with more lines opens with the unchanged ones folded. */
const LONG_FILE = 5_000;

const NO_KEYS = {};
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
const places = new Map<string, Place>();

interface TabProps {
  issue: Issue;
  onOpenChat: (id: string) => void;
}

/** The task's changes, one repository at a time, and the comments on them. */
export default function DiffTab({ issue, onOpenChat }: TabProps) {
  const taskKey = issue.key;
  const visible = useVisible();
  const { data: repos, error } = usePoll(
    useCallback(() => listTaskRepos(taskKey), [taskKey]),
    POLL_MS,
    { active: visible },
  );
  const [dir, setDir] = useKept<string | null>(repoKey(taskKey), null);
  const [review, setReview, unsaved] = useReview(taskKey);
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
    <div className="review-tab">
      <RepoDiff
        key={repo.path}
        taskKey={taskKey}
        repo={repo}
        visible={visible}
        review={review}
        onReview={setReview}
      >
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
      <ReviewBar
        issue={issue}
        repos={repos}
        review={review}
        unsaved={unsaved}
        onChange={setReview}
        onOpenChat={onOpenChat}
      />
    </div>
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
  review: Review;
  onReview: (change: (r: Review) => Review) => void;
  children: ReactNode;
}

function RepoDiff(p: RepoProps) {
  const { taskKey, repo, visible, review, onReview } = p;
  const [scope, setScope] = useKept<Scope>(scopeKey(repo.path), BRANCH);
  const [base, setBase] = useState(() => readBase(repo.path));
  const [picked, setPicked] = useKept<string | null>(
    pickedKey(repo.path),
    null,
  );
  const [wanted, setWanted] = useKept<string | null>(
    wantedKey(repo.path),
    null,
  );
  const [goTo, setGoTo] = useKept<string | null>(noteKey(taskKey), null);
  const [unfolded, setUnfolded] = useKept<string[]>(foldersKey(repo.path), []);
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
  const wantedFolder = folders.find((f) =>
    f.files.some((x) => x.path === wanted),
  );
  const shown = folders
    .filter((f) => !f.foreign || f === wantedFolder || unfolded.includes(f.dir))
    .flatMap((f) => f.files);
  // The open file stays open when one that sorts before it appears, or when
  // the user's earlier pick is back. In another scope the pick is tried first.
  const [last, setLast] = useKept<{ asked: string; path: string } | null>(
    openedKey(repo.path),
    null,
  );
  const { comments, draft } = review;
  const commit = scope.kind === "commit" ? scope.sha : null;
  // The agent committed or reverted the file while a comment is written: the
  // editor stays, else the next keys would do something in another file.
  const writing =
    draft &&
    inScope(draft, repo.dir, commit) &&
    last?.asked === asked &&
    last.path === draft.path
      ? draft
      : null;
  const orphan =
    !!writing &&
    !!changes &&
    !changes.files.some((f) => f.path === writing.path);
  const missing =
    wanted !== null && !wantedFolder && (changes || poll.error)
      ? wanted
      : orphan
        ? writing.path
        : null;
  // It is drawn in another place then, without the focus.
  const wasOrphan = useRef(orphan);
  useEffect(() => {
    if (wasOrphan.current === orphan) return;
    wasOrphan.current = orphan;
    if (writing) setGoTo(writing.id);
  }, [orphan, writing, setGoTo]);
  const file =
    missing !== null
      ? undefined
      : (last?.asked === asked && shown.find((f) => f.path === last.path)) ||
        shown.find((f) => f.path === picked) ||
        shown[0];
  const opened = file?.path;
  useEffect(() => {
    if (opened === undefined) return;
    if (last?.asked !== asked || last.path !== opened)
      // Unless another one was picked since this was drawn.
      setLast((now) => (now === last ? { asked, path: opened } : now));
  }, [opened, asked, last, setLast]);
  // Opened: from here on it is a file like any other.
  useEffect(() => {
    if (!wantedFolder) return;
    const { dir, foreign } = wantedFolder;
    if (foreign)
      setUnfolded((all) => (all.includes(dir) ? all : [...all, dir]));
    setWanted(null);
  }, [wantedFolder, setUnfolded, setWanted]);
  const open = useCallback(
    (path: string) => {
      setPicked(path);
      setLast({ asked, path });
      setWanted(null);
      setGoTo(null);
    },
    [asked, setPicked, setLast, setWanted, setGoTo],
  );
  const fold = useCallback(
    (dir: string) =>
      setUnfolded((all) =>
        all.includes(dir) ? all.filter((d) => d !== dir) : [...all, dir],
      ),
    [setUnfolded],
  );
  const pickScope = (s: Scope) => {
    setScope(s);
    setWanted(null);
    setGoTo(null);
  };

  const viewScope =
    scope.kind === "branch" ? `branch:${changes?.base ?? ""}` : scopeId(scope);
  const { viewed, toggle: toggleViewed } = useViewed({
    taskKey,
    dir: repo.dir,
    scope: viewScope,
    changes,
    marks: review.viewed,
    onReview,
  });

  const own = useMemo(
    () => comments.filter((c) => inScope(c, repo.dir, commit)),
    [comments, repo.dir, commit],
  );
  const path = missing ?? file?.path;
  const ofFile = useMemo(() => own.filter((c) => c.path === path), [own, path]);
  const onArrived = useCallback(() => setGoTo(null), [setGoTo]);
  /** What the open editor holds is saved first. */
  const edit = (c: Comment) => {
    onReview((r) => ({ ...closeEditor(r), draft: c }));
    setGoTo(c.id);
  };
  const fileReview: FileReview = {
    comments: ofFile,
    draft:
      draft && draft.path === path && inScope(draft, repo.dir, commit)
        ? draft
        : null,
    goTo,
    onArrived,
    onEdit: edit,
    onDelete: (c) => onReview((r) => removeComments(r, [c])),
    onType: (text) =>
      onReview((r) => (r.draft ? { ...r, draft: { ...r.draft, text } } : r)),
    onSave: () => onReview(closeEditor),
    onCancel: () => onReview((r) => ({ ...r, draft: null })),
  };
  const addComment = (path: string, anchor: Anchor) =>
    edit({
      ...anchor,
      id: crypto.randomUUID(),
      dir: repo.dir,
      commit,
      path,
      ...(scope.kind === "uncommitted" &&
        anchor.side === "old" && { uncommitted: true }),
      text: "",
    });

  const step = (by: 1 | -1) => {
    const next = shown[file ? shown.indexOf(file) + by : 0];
    if (next) open(next.path);
  };
  // What is typed until the editor has the focus again is not a key.
  const refocusing = draft !== null && goTo === draft.id;
  const keys = {
    KeyJ: () => step(1),
    KeyK: () => step(-1),
    KeyS: toggleSplit,
    KeyC: toggleFolded,
    KeyV: () => file && toggleViewed(file),
  };
  useKeys(refocusing ? NO_KEYS : keys);

  const place = `${repo.path} ${asked} ${file?.path}`;

  const pickBase = (name: string) => {
    writeBase(repo.path, name);
    setBase(name);
  };
  const total = (side: "added" | "removed") =>
    changes?.files.reduce((n, f) => n + (f[side] ?? 0), 0) ?? 0;

  return (
    <div className="review">
      <div className="review-bar">
        {p.children}
        <ScopeSelect scope={scope} known={known} onPick={pickScope} />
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
        {changes && changes.files.length > 0 && (
          <span className="review-total">
            {viewed.size}/{changes.files.length} viewed
          </span>
        )}
        {changes && (
          <span className="review-total">
            {plural(changes.files.length, "file")}
            {changes.cut && "+"}{" "}
            <LineCounts added={total("added")} removed={total("removed")} />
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
      {changes?.cut && (
        <div className="review-note">
          Too many files: only the first {changes.files.length} are listed
        </div>
      )}
      {changes?.files.length === 0 && (
        <div className="review-note">No changes</div>
      )}
      {missing !== null && <MissingFile path={missing} review={fileReview} />}
      {changes && changes.files.length > 0 && (
        <div className="review-body">
          <FileList
            folders={folders}
            unfolded={unfolded}
            current={file?.path}
            comments={own}
            viewed={viewed}
            onPick={open}
            onFold={fold}
          />
          <div className="review-file">
            {file && (
              <OpenFile
                // Its own state and scroll position for each.
                key={place}
                place={place}
                taskKey={taskKey}
                dir={repo.dir}
                changes={changes}
                file={file}
                split={split}
                folded={folded}
                review={fileReview}
                onComment={(anchor) => addComment(file.path, anchor)}
                viewed={viewed.has(file.path)}
                onViewed={() => toggleViewed(file)}
              />
            )}
          </div>
        </div>
      )}
    </div>
  );
}

/** The comments of a file whose lines are not shown. */
const NotesOnly = ({ review }: { review: FileReview }) =>
  withDraft(review.comments, review.draft).map((c) => (
    <ReviewNote
      key={c.id}
      comment={c}
      place={placeOf(c, null, [])}
      gone
      review={review}
    />
  ));

/** A file asked for from a chat or a comment that has no changes here. */
const MissingFile = ({
  path,
  review,
}: {
  path: string;
  review: FileReview;
}) => (
  <div className="review-missing">
    <div className="review-note">{path} has no changes in this view</div>
    <NotesOnly review={review} />
  </div>
);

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
  comments: Comment[];
  viewed: ReadonlySet<string>;
  onPick: (path: string) => void;
  onFold: (dir: string) => void;
}

// The list may be long, and is not about what is typed in a comment.
const FileList = memo(function FileList(p: ListProps) {
  const { folders, unfolded, current, onPick, onFold } = p;
  const counts = new Map<string, number>();
  for (const { path } of p.comments)
    counts.set(path, (counts.get(path) ?? 0) + 1);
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
                const notes = counts.get(f.path) ?? 0;
                const viewed = p.viewed.has(f.path);
                return (
                  <button
                    type="button"
                    key={f.path}
                    className={`review-row ${viewed ? "viewed" : ""}`}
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
                    {notes > 0 && (
                      <span
                        className="notes-count"
                        title={plural(notes, "comment")}
                      >
                        💬{notes}
                      </span>
                    )}
                    <LineCounts added={f.added} removed={f.removed} />
                    <span className="seen" title={viewed ? "Viewed" : ""}>
                      {viewed && "✓"}
                    </span>
                  </button>
                );
              })}
          </div>
        );
      })}
    </nav>
  );
});

interface OpenProps {
  place: string;
  taskKey: string;
  dir: string;
  changes: Changes;
  file: ChangedFile;
  split: boolean;
  folded: boolean;
  review: FileReview;
  onComment: (a: Anchor) => void;
  viewed: boolean;
  onViewed: () => void;
}

function OpenFile(p: OpenProps) {
  const { taskKey, dir, changes, file } = p;
  const [agreed, setAgreed] = useState(false);
  const [data, setData] = useState<FileDiff | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  // One that grew stays on screen, with the comment that is being written.
  const wait = isLarge(file) && !agreed && !data;
  const [attempt, setAttempt] = useState(0);

  // The list is polled; the file is read again only when one of these changes,
  // or after a failure.
  const version = [
    changes.from,
    changes.to,
    file.stamp,
    file.status,
    file.old_path,
  ].join();
  // biome-ignore lint/correctness/useExhaustiveDependencies: see `version`
  useEffect(() => {
    if (wait) return;
    let current = true;
    let again: ReturnType<typeof setTimeout>;
    getFileDiff(taskKey, dir, changes, file).then(
      (d) => {
        if (!current) return;
        // Same lines: keep the object, so that nothing is drawn again.
        setData((old) =>
          old && JSON.stringify(old) === JSON.stringify(d) ? old : d,
        );
        setError(null);
      },
      (e) => {
        if (!current) return;
        setError(toApiError(e));
        again = setTimeout(() => setAttempt((n) => n + 1), POLL_MS);
      },
    );
    return () => {
      current = false;
      clearTimeout(again);
    };
  }, [taskKey, dir, version, wait, attempt]);

  const lines = data?.diff.hunks.reduce((n, h) => n + h.lines.length, 0) ?? 0;
  const long = lines > LONG_FILE;
  const [whole, setWhole] = useState(false);

  return (
    <>
      <header className="review-path">
        <span>
          {file.old_path && <span className="muted">{file.old_path} → </span>}
          {file.path}
        </span>
        <label>
          <input type="checkbox" checked={p.viewed} onChange={p.onViewed} />{" "}
          Viewed
        </label>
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
        <div className="review-missing">
          <div className="review-note">Binary file</div>
          <NotesOnly review={p.review} />
        </div>
      ) : (
        <FileDiffView
          diff={data.diff}
          path={file.path}
          split={p.split}
          fold={p.folded || (long && !whole)}
          place={places.get(p.place) ?? null}
          onPlace={(at) => void places.set(p.place, at)}
          review={p.review}
          onComment={p.onComment}
        >
          <LineCounts added={file.added} removed={file.removed} />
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
