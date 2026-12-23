import { isGap, type Line, type Row } from "./diffRows";

/** A comment on lines of a file's diff, and what finds these lines again. */
export interface Comment extends Anchor {
  id: string;
  /** The repository: a folder of the task. */
  dir: string;
  /** Made to a single commit; null for the files on disk. */
  commit: string | null;
  path: string;
  /** Made to old lines of the uncommitted changes: the whole branch may start
   * from others. */
  uncommitted?: boolean;
  text: string;
}

export interface Anchor {
  lines: { mark: "+" | "-" | " "; text: string }[];
  /** The file they are looked for in. */
  side: Side;
  /** The number of the first line, on the side of the comment. */
  start: number;
  /** What stands right before and after them and nowhere else in the file;
   * null when nothing near does. */
  above: string[] | null;
  below: string[] | null;
  /** No other place of the file had the same lines. */
  once: boolean;
  /** Which of the places with the same lines it was, in what file. */
  nth: number;
  file: string;
}

/** What is kept of a task's review. */
export interface Review {
  comments: Comment[];
  /** The open editor. A comment that is edited is in `comments` too. */
  draft: Comment | null;
  /** Files looked through, by `viewedKey`; the hash is null until it is told. */
  viewed: Record<string, { stamp: string; hash: string | null }>;
}

export const NO_REVIEW: Review = { comments: [], draft: null, viewed: {} };

/** Lines of the diff by their `index`, both ends included. */
export interface Range {
  from: number;
  to: number;
}

/** Line numbers. `old`: in the file before the changes. */
export interface Place {
  side: "old" | "now";
  first: number;
  last: number;
}

type Side = Place["side"];

/** Lines around a comment that are remembered at most. */
const CONTEXT = 40;
/** So many new lines may come between a comment and what stood beside it. */
const NEAR = 8;
/** A comment quotes no more lines than this. */
const QUOTE_MAX = 20;

const MARK = { add: "+", del: "-", same: " " } as const;
/** Tells one place from another, unlike `}`. */
const telling = (text: string) => /[\p{L}\p{N}_]{3}/u.test(text);

/** The commented lines that stand in the file of the comment's side. */
const wanted = (a: Anchor) =>
  a.lines.filter((l) => a.side === "old" || l.mark !== "-").map((l) => l.text);

const indent = (text: string) =>
  text.trim() ? text.search(/\S/) : Number.POSITIVE_INFINITY;

/** One side of the diff; gaps stay, as lines are missing there. */
const sideLines = (all: Line[], side: Side) =>
  all.filter((l) => isGap(l) || l[side] !== null);

/** A text in the file, null for a gap. */
type Text = string | null;
/** Stands before the first line and after the last one. */
const EDGE = "\0";
const textsOf = (seq: Line[]): Text[] => [
  EDGE,
  ...seq.map((l) => (isGap(l) ? null : l.text)),
  EDGE,
];

/** Where `part` stands in the file. */
function matches(file: Text[], part: string[]): number[] {
  const out: number[] = [];
  for (let at = 0; at + part.length <= file.length; at++)
    if (part.every((t, i) => file[at + i] === t)) out.push(at);
  return out;
}

/** The nearest lines before or after a place that stand only there. */
function context(file: Text[], from: number, step: 1 | -1): string[] | null {
  const part: string[] = [];
  for (let i = from; part.length < CONTEXT; i += step) {
    const text = file[i];
    if (typeof text !== "string") return null;
    if (step > 0) part.push(text);
    else part.unshift(text);
    if (!part.some((t) => t === EDGE || telling(t))) continue;
    if (matches(file, part).length === 1) return part;
  }
  return null;
}

/** Tells whether a file is the same as before. */
function fingerprint(file: Text[]): string {
  let hash = 0;
  for (const c of JSON.stringify(file))
    hash = (Math.imul(hash, 31) + (c.codePointAt(0) ?? 0)) | 0;
  return `${file.length}:${hash}`;
}

/**
 * What a comment on the lines of `range` remembers; null when there are none.
 * `only`: the side chosen in the split view.
 */
export function anchorAt(
  all: Line[],
  range: Range,
  only?: Side,
): Anchor | null {
  const picked = all.slice(range.from, range.to + 1);
  // Lines with a gap between them do not stand together.
  const begin = picked.findIndex((l) => !isGap(l));
  const gap = picked.findIndex((l, i) => i > begin && isGap(l));
  const rows = picked
    .slice(Math.max(begin, 0), gap < 0 ? undefined : gap)
    .filter(
      (l): l is Row & { kind: keyof typeof MARK } =>
        !isGap(l) && l.kind !== "note" && (!only || l[only] !== null),
    );
  if (rows.length === 0) return null;
  // Without a chosen side only removed lines are looked for in the old file.
  const side = only ?? (rows.some((r) => r.now !== null) ? "now" : "old");
  const own = rows.filter((r) => r[side] !== null);
  const seq = sideLines(all, side);
  const file = textsOf(seq);
  const first = seq.indexOf(own[0]) + 1;
  const found = matches(
    file,
    own.map((r) => r.text),
  );
  return {
    lines: rows.map((r) => ({ mark: MARK[r.kind], text: r.text })),
    side,
    start: own[0][side] ?? 1,
    above: context(file, first - 1, -1),
    below: context(file, first + own.length, 1),
    once: found.length === 1,
    nth: found.indexOf(first),
    file: fingerprint(file),
  };
}

/** Where the commented lines begin in a file that changed since. */
function placeIn(file: Text[], a: Anchor): number | null {
  const texts = wanted(a);
  const found = matches(file, texts);
  const stands = (part: string[] | null) => (part ? matches(file, part) : []);
  const [above, below] = [stands(a.above), stands(a.below)];
  const known = new Set([
    ...[...(a.above ?? []), ...(a.below ?? [])].filter(telling),
    ...texts.filter((t) => t.trim()),
  ]);
  const depth = Math.min(...texts.map(indent));
  // Lines that came between. Not a copy of what is there already: then it is
  // a similar place that came, or the commented one that went.
  const between = (from: number, to: number) =>
    from <= to && !file.slice(from, to).some((t) => t === null || known.has(t))
      ? to - from
      : Number.POSITIVE_INFINITY;
  // A line that closes the block above leads out of it, to another one.
  const leaves = (from: number, to: number) =>
    file.slice(from, to).some((t) => t !== null && indent(t) < depth);
  const once = a.once && found.length === 1;

  const places = found.filter((at) => {
    const begin = above.length === 1 && above[0] + (a.above?.length ?? 0);
    if (begin !== false && leaves(begin, at)) return false;
    const before = begin === false ? null : between(begin, at);
    const after =
      below.length === 1 ? between(at + texts.length, below[0]) : null;
    if (before !== null && after !== null)
      return (
        (before <= NEAR && after <= NEAR) ||
        (once && Number.isFinite(before + after) && (!before || !after))
      );
    // One side was edited: enough for lines like no other in the file.
    return (
      once &&
      ((before === 0 && below.length === 0) ||
        (after === 0 && above.length === 0))
    );
  });
  return places.length === 1 ? places[0] : null;
}

/**
 * Where the commented lines are now; null when they are gone. Never a guess:
 * a comment beside other code is worse than one that says so.
 */
export function locate(a: Anchor, all: Line[]): Range | null {
  const seq = sideLines(all, a.side);
  const file = textsOf(seq);
  const texts = wanted(a);
  const place =
    fingerprint(file) === a.file
      ? matches(file, texts)[a.nth]
      : placeIn(file, a);
  if (place === null) return null;
  const at = place - 1;

  let from = (seq[at] as Row).index;
  let to = (seq[at + texts.length - 1] as Row).index;
  if (a.side === "now") {
    // Removed lines at the ends of the comment, if they are still shown.
    const removed = new Set(
      a.lines.filter((l) => l.mark === "-").map((l) => l.text),
    );
    const own = (l: Line | undefined) =>
      !!l && !isGap(l) && l.kind === "del" && removed.has(l.text);
    while (own(all[from - 1])) from--;
    while (own(all[to + 1])) to++;
  }
  return { from, to };
}

/** The `index`es of the lines in `range` that the comment is about. */
export function linesIn(a: Anchor, range: Range, all: Line[]): number[] {
  const has = (removed: boolean) =>
    a.lines.some((l) => (l.mark === "-") === removed);
  const [removed, now] = [has(true), has(false)];
  return all
    .slice(range.from, range.to + 1)
    .flatMap((l) =>
      !isGap(l) && (l.kind === "del" ? removed : now && l[a.side] !== null)
        ? [l.index]
        : [],
    );
}

/** The numbers of a comment's lines: now, or as they were when it was made. */
export function placeOf(a: Anchor, range: Range | null, all: Line[]): Place {
  const { side } = a;
  const numbers = range
    ? all
        .slice(range.from, range.to + 1)
        .flatMap((l) => (isGap(l) ? [] : (l[side] ?? [])))
    : [];
  return numbers.length > 0
    ? { side, first: numbers[0], last: numbers[numbers.length - 1] }
    : { side, first: a.start, last: a.start + wanted(a).length - 1 };
}

/** "line 4", "old lines 4–6". */
export const placeText = ({ side, first, last }: Place) =>
  (side === "old" ? "old " : "") +
  (first === last ? `line ${first}` : `lines ${first}–${last}`);

export const inScope = (c: Comment, dir: string, commit: string | null) =>
  c.dir === dir && c.commit === commit;

export const viewedKey = (dir: string, scope: string, path: string) =>
  JSON.stringify([dir, scope, path]);

/** Changes the mark of a viewed file; null takes it away. */
export function withMark(
  r: Review,
  key: string,
  mark: Review["viewed"][string] | null,
): Review {
  const { [key]: _, ...viewed } = r.viewed;
  if (mark) viewed[key] = mark;
  return { ...r, viewed };
}

/** Without these comments, unless they were edited since. */
export function removeComments(r: Review, gone: Comment[]): Review {
  const isGone = (c: Comment | null) =>
    gone.some((g) => g.id === c?.id && g.text === c.text.trim());
  return {
    ...r,
    comments: r.comments.filter((c) => !isGone(c)),
    // An editor that changed nothing would bring its comment back.
    draft: isGone(r.draft) ? null : r.draft,
  };
}

const isNew = (draft: Comment, comments: Comment[]) =>
  !comments.some((c) => c.id === draft.id);

/** The comments, and the one that is being written. */
export const withDraft = (comments: Comment[], draft: Comment | null) =>
  draft && isNew(draft, comments) ? [...comments, draft] : comments;

/** With the text of the editor among the comments. An empty one is dropped. */
export function closeEditor(r: Review): Review {
  const d = r.draft && { ...r.draft, text: r.draft.text.trim() };
  if (!d?.text) return { ...r, draft: null };
  return {
    ...r,
    draft: null,
    comments: isNew(d, r.comments)
      ? [...r.comments, d]
      : r.comments.map((c) => (c.id === d.id ? d : c)),
  };
}

/** Whether the open editor holds what is not in a comment yet. */
export function unsaved({ draft, comments }: Review): boolean {
  const text = draft?.text.trim();
  return !!text && text !== comments.find((c) => c.id === draft?.id)?.text;
}

export interface Note {
  comment: Comment;
  place: Place;
  /** `unchecked`: the lines could not be read. */
  state: "found" | "gone" | "unchecked";
}

function noteText({ comment: c, place, state }: Note): string {
  const { side, first, last } = place;
  const numbers = first === last ? `${first}` : `${first}-${last}`;
  const about = [
    side === "old" && placeText(place),
    c.commit && `in commit ${c.commit.slice(0, 8)}`,
    state === "gone" && "these lines are different by now",
    state === "unchecked" && "line numbers from when this was written",
  ].filter(Boolean);
  const where =
    `${c.dir}/${c.path}${side === "now" ? `:${numbers}` : ""}` +
    (about.length > 0 ? ` (${about.join(", ")})` : "");
  const code = c.lines
    .slice(0, QUOTE_MAX)
    .map((l) => l.mark + l.text)
    .join("\n");
  const more = c.lines.length - QUOTE_MAX;
  // Longer than any fence in the code itself.
  const ticks = [...code.matchAll(/`{3,}/g)].map((m) => m[0].length);
  const fence = "`".repeat(Math.max(3, ...ticks.map((n) => n + 1)));
  return [
    where,
    `${fence}diff\n${code}\n${fence}`,
    more > 0 && `(and ${more} more ${more === 1 ? "line" : "lines"})`,
    c.text,
  ]
    .filter(Boolean)
    .join("\n");
}

/** The comments as one message. `folder` holds the task's repositories. */
export function reviewMessage(notes: Note[], folder: string): string {
  const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const sorted = [...notes].sort(
    (a, b) =>
      order(a.comment.dir, b.comment.dir) ||
      order(a.comment.path, b.comment.path) ||
      a.place.first - b.place.first,
  );
  return [
    `Review comments on the code. The paths are from ${folder}.`,
    ...sorted.map((n, i) => `${i + 1}. ${noteText(n)}`),
  ].join("\n\n");
}
