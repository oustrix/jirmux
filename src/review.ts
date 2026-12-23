import { isGap, type Line, type Row } from "./diffRows";

/** A comment on lines of a file's diff, and what finds these lines again. */
export interface Comment extends Anchor {
  id: string;
  /** The repository: a folder of the task. */
  dir: string;
  /** Made to a single commit; null for the files on disk. */
  commit: string | null;
  path: string;
  text: string;
}

export interface Anchor {
  lines: { mark: "+" | "-" | " "; text: string }[];
  /** The number of the first line, on the side of the comment. */
  start: number;
  /** The nearest line first. */
  above: string[];
  below: string[];
  /** No other place of the file had the same lines. */
  only: boolean;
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

/** Line numbers. `old`: lines that are removed. */
export interface Place {
  side: "old" | "now";
  first: number;
  last: number;
}

type Side = Place["side"];

/** How many lines around a comment are remembered. */
const CONTEXT = 4;
/** How far from the comment such a line may have moved. */
const NEAR = 8;
/** A comment quotes no more lines than this. */
const QUOTE_MAX = 20;

const MARK = { add: "+", del: "-", same: " " } as const;
/** Tells one place from another, unlike `}`. */
const telling = (text: string) => /[\p{L}\p{N}_]{3}/u.test(text);

/** Only removed lines are looked for in the old file. */
const sideOf = (lines: Anchor["lines"]): Side =>
  lines.some((l) => l.mark !== "-") ? "now" : "old";
const wanted = (a: Anchor) => {
  const side = sideOf(a.lines);
  return a.lines.filter((l) => side === "old" || l.mark !== "-");
};

/** One side of the diff; gaps stay, as lines are missing there. */
const sideLines = (all: Line[], side: Side) =>
  all.filter((l) => isGap(l) || l[side] !== null);
const textOf = (l: Line | undefined) => (l && !isGap(l) ? l.text : null);

function matches(side: Line[], texts: string[]): number[] {
  const out: number[] = [];
  for (let at = 0; at + texts.length <= side.length; at++)
    if (texts.every((t, i) => textOf(side[at + i]) === t)) out.push(at);
  return out;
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
  const rows = all
    .slice(range.from, range.to + 1)
    .filter(
      (l): l is Row & { kind: keyof typeof MARK } =>
        !isGap(l) && l.kind !== "note" && (!only || l[only] !== null),
    );
  if (rows.length === 0) return null;
  const lines = rows.map((r) => ({ mark: MARK[r.kind], text: r.text }));
  const side = sideOf(lines);
  const own = rows.filter((r) => r[side] !== null);
  const seq = sideLines(all, side);
  const first = seq.indexOf(own[0]);
  const texts = (part: Line[]) =>
    part.map(textOf).filter((t): t is string => t !== null);
  return {
    lines,
    start: own[0][side] ?? 1,
    above: texts(seq.slice(Math.max(0, first - CONTEXT), first)).reverse(),
    below: texts(seq.slice(first + own.length, first + own.length + CONTEXT)),
    only:
      matches(
        seq,
        own.map((r) => r.text),
      ).length === 1,
  };
}

/**
 * Where the commented lines are now; null when they are gone. Never a guess:
 * a comment beside other code is worse than one that says so.
 */
export function locate(a: Anchor, all: Line[]): Range | null {
  const side = sideOf(a.lines);
  const seq = sideLines(all, side);
  const texts = wanted(a).map((l) => l.text);
  const found = matches(seq, texts);
  const around = [a.above.filter(telling), a.below.filter(telling)];
  const total = around[0].length + around[1].length;
  const known = (at: number) => {
    const end = at + texts.length;
    const near = [
      seq.slice(Math.max(0, at - NEAR), at),
      seq.slice(end, end + NEAR),
    ].map((part) => new Set(part.map(textOf)));
    return around.reduce(
      (n, side, i) => n + side.filter((t) => near[i].has(t)).length,
      0,
    );
  };
  const shift = (at: number) =>
    Math.abs(((seq[at] as Row)[side] ?? 0) - a.start);
  const best = found
    .map((at) => ({ at, score: known(at) }))
    .sort((x, y) => y.score - x.score || shift(x.at) - shift(y.at))[0];
  if (!best) return null;
  const sure =
    best.score * 2 >= total ||
    (a.only && found.length === 1 && texts.some(telling));
  if (!sure) return null;

  let from = (seq[best.at] as Row).index;
  let to = (seq[best.at + texts.length - 1] as Row).index;
  if (side === "now") {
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
      !isGap(l) && (l.kind === "del" ? removed : now) ? [l.index] : [],
    );
}

/** The numbers of a comment's lines: now, or as they were when it was made. */
export function placeOf(a: Anchor, range: Range | null, all: Line[]): Place {
  const side = sideOf(a.lines);
  const numbers = range
    ? all
        .slice(range.from, range.to + 1)
        .flatMap((l) => (isGap(l) ? [] : (l[side] ?? [])))
    : [];
  return numbers.length > 0
    ? { side, first: numbers[0], last: numbers[numbers.length - 1] }
    : { side, first: a.start, last: a.start + wanted(a).length - 1 };
}

/** "line 4", "removed lines 4–6". */
export const placeText = ({ side, first, last }: Place) =>
  (side === "old" ? "removed " : "") +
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
  gone: boolean;
}

function noteText({ comment: c, place, gone }: Note): string {
  const { side, first, last } = place;
  const numbers = first === last ? `${first}` : `${first}-${last}`;
  const about = [
    side === "old" && placeText(place),
    c.commit && `in commit ${c.commit.slice(0, 8)}`,
    gone && "these lines are different by now",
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
