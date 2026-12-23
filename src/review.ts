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
  /** What is around them, the nearest line first. */
  above: string[];
  below: string[];
  /** What told this place from all others with the same lines. */
  proofs: Proof[];
  /** Which of the places with these lines it was, and how many there were. */
  nth: number;
  twins: number;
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

/** How many lines around a comment are remembered. */
const CONTEXT = 4;
/** How far from the comment such a line may be by now. */
const NEAR = 8;
/** A comment quotes no more lines than this. */
const QUOTE_MAX = 20;

const MARK = { add: "+", del: "-", same: " " } as const;
/** Tells one place from another, unlike `}`. */
const telling = (text: string) => /[\p{L}\p{N}_]{3}/u.test(text);

/** The commented lines that stand in the file of the comment's side. */
const wanted = (a: Anchor) =>
  a.lines.filter((l) => a.side === "old" || l.mark !== "-").map((l) => l.text);

/** One side of the diff; gaps stay, as lines are missing there. */
const sideLines = (all: Line[], side: Side) =>
  all.filter((l) => isGap(l) || l[side] !== null);
const textOf = (l: Line | undefined) => (l && !isGap(l) ? l.text : null);

/** Where `texts` stand one after another. */
function matches(side: Line[], texts: string[]): number[] {
  const out: number[] = [];
  for (let at = 0; at + texts.length <= side.length; at++)
    if (texts.every((t, i) => textOf(side[at + i]) === t)) out.push(at);
  return out;
}

/** Lines beside a place, the nearest first, up to a gap. */
function beside(side: Line[], from: number, step: 1 | -1, most: number) {
  const out: string[] = [];
  for (let i = from; out.length < most; i += step) {
    const text = textOf(side[i]);
    if (text === null) break;
    out.push(text);
  }
  return out;
}

/** The same lines, also where the file begins or ends. */
const same = (a: string[], b: string[]) =>
  a.length === b.length && a.every((t, i) => t === b[i]);

/** All telling lines are there in the same order, maybe with new ones. */
function inOrder(known: string[], now: string[]): boolean {
  const left = known.filter(telling);
  for (const text of now) if (text === left[0]) left.shift();
  return left.length === 0;
}

type Around = Pick<Anchor, "above" | "below">;
/** What a place with the commented lines may have in common with the one the
 * comment was made on. */
const PROOFS = {
  text: (_: Around, _seq: Line[], _at: number, texts: string[]) =>
    texts.some(telling),
  above: ({ above }: Around, seq: Line[], at: number) =>
    above.some(telling) && same(above, beside(seq, at - 1, -1, CONTEXT)),
  below: ({ below }: Around, seq: Line[], at: number, texts: string[]) =>
    below.some(telling) &&
    same(below, beside(seq, at + texts.length, 1, CONTEXT)),
  around: (a: Around, seq: Line[], at: number, texts: string[]) =>
    [...a.above, ...a.below].some(telling) &&
    inOrder(a.above, beside(seq, at - 1, -1, NEAR)) &&
    inOrder(a.below, beside(seq, at + texts.length, 1, NEAR)),
};
type Proof = keyof typeof PROOFS;

/** The only place the proof holds for; undefined when it tells none. */
function single(
  proof: Proof,
  a: Around,
  seq: Line[],
  texts: string[],
  found: number[],
): number | undefined {
  const places = found.filter((at) => PROOFS[proof](a, seq, at, texts));
  return places.length === 1 ? places[0] : undefined;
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
  // Without a chosen side only removed lines are looked for in the old file.
  const side = only ?? (rows.some((r) => r.now !== null) ? "now" : "old");
  const own = rows.filter((r) => r[side] !== null);
  const seq = sideLines(all, side);
  const first = seq.indexOf(own[0]);
  const texts = own.map((r) => r.text);
  const around = {
    above: beside(seq, first - 1, -1, CONTEXT),
    below: beside(seq, first + own.length, 1, CONTEXT),
  };
  const found = matches(seq, texts);
  return {
    ...around,
    lines: rows.map((r) => ({ mark: MARK[r.kind], text: r.text })),
    side,
    start: own[0][side] ?? 1,
    proofs: (Object.keys(PROOFS) as Proof[]).filter(
      (p) => single(p, around, seq, texts, found) === first,
    ),
    nth: found.indexOf(first),
    twins: found.length,
  };
}

/**
 * Where the commented lines are now; null when they are gone. Never a guess:
 * a comment beside other code is worse than one that says so. A similar place
 * had the same lines before too, so only what no such place had counts.
 */
export function locate(a: Anchor, all: Line[]): Range | null {
  const seq = sideLines(all, a.side);
  const texts = wanted(a);
  const found = matches(seq, texts);
  // Where a place is missing, its neighbour may stand beside what was beside
  // it: one side proves nothing then.
  const proofs = a.proofs.filter(
    (p) => found.length >= a.twins || p === "text" || p === "around",
  );
  const places = new Set(
    proofs.flatMap((p) => single(p, a, seq, texts, found) ?? []),
  );
  if (places.size > 1) return null;
  let [at] = places;
  // Nothing told it from its twins: it is there as long as all of them are.
  if (a.proofs.length === 0 && found.length === a.twins) {
    const twin = found[a.nth];
    if (
      same(a.above, beside(seq, twin - 1, -1, CONTEXT)) &&
      same(a.below, beside(seq, twin + texts.length, 1, CONTEXT))
    )
      at = twin;
  }
  if (at === undefined) return null;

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
