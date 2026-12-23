import type { ChangedFile, Diff } from "./api";

/** One line of a file's diff. */
export interface Row {
  kind: "same" | "add" | "del" | "note";
  old: number | null;
  now: number | null;
  text: string;
  /** Its place among all lines of the diff. */
  index: number;
  /** Which change of the file it belongs to; null for an unchanged line. */
  change: number | null;
}
/** Unchanged lines that are not shown. */
export interface Gap {
  gap: number;
}
export type Line = Row | Gap;
export const isGap = (l: object): l is Gap => "gap" in l;

const KIND: Record<string, Row["kind"]> = {
  "+": "add",
  "-": "del",
  "\\": "note",
};

/** The lines of a diff in order. Changed lines side by side are one change. */
export function diffLines(diff: Diff): Line[] {
  const out: Line[] = [];
  let next = 1;
  let changes = 0;
  for (const h of diff.hunks) {
    let old = h.old_start ?? 1;
    let now = h.new_start ?? 1;
    if (now > next) out.push({ gap: now - next });
    let inside = false;
    for (const line of h.lines) {
      const kind = KIND[line[0]] ?? "same";
      if (kind === "same") inside = false;
      else if (kind !== "note" && !inside) {
        inside = true;
        changes++;
      }
      out.push({
        kind,
        old: kind === "same" || kind === "del" ? old++ : null,
        now: kind === "same" || kind === "add" ? now++ : null,
        text: line.slice(1),
        index: out.length,
        change: inside ? changes - 1 : null,
      });
    }
    // 0 when the file is gone.
    next = Math.max(now, 1);
  }
  return out;
}

export const countChanges = (lines: Line[]) =>
  lines.reduce(
    (n, l) => (isGap(l) || l.change === null ? n : Math.max(n, l.change + 1)),
    0,
  );

/** Leaves `context` unchanged lines around each change, and those in `keep`. */
export function foldLines(
  lines: Line[],
  context = 5,
  keep: ReadonlySet<number> = new Set(),
): Line[] {
  const near = new Array<boolean>(lines.length).fill(false);
  lines.forEach((l, i) => {
    if (keep.has(i)) near[i] = true;
    if (isGap(l) || l.change === null) return;
    near.fill(true, Math.max(0, i - context), i + context + 1);
  });
  const out: Line[] = [];
  lines.forEach((l, i) => {
    if (near[i] && !isGap(l)) {
      out.push(l);
      return;
    }
    const hidden = isGap(l) ? l.gap : l.kind === "note" ? 0 : 1;
    if (!hidden) return;
    const last = out.at(-1);
    if (last && isGap(last)) last.gap += hidden;
    else out.push({ gap: hidden });
  });
  return out;
}

/** How many lines on each side of the reader tell the place. */
const PLACE = 15;

/** A line and what is around it, to find it again in an update of the diff. */
export interface Spot {
  index: number;
  /** From `index - PLACE` to `index + PLACE`. */
  around: (Line | undefined)[];
}

export const spotAt = (lines: Line[], index: number): Spot => ({
  index,
  around: Array.from(
    { length: 2 * PLACE + 1 },
    (_, i) => lines[index - PLACE + i],
  ),
});

/**
 * Where the spot is now: the place whose surroundings are most alike, the
 * nearest one of equals. The line itself may have been edited.
 */
export function findSpot({ index, around }: Spot, now: Line[]): number {
  const alike = (a?: Line, b?: Line) =>
    !!a &&
    !!b &&
    !isGap(a) &&
    !isGap(b) &&
    a.kind === b.kind &&
    a.text === b.text;
  let best = index;
  let most = 0;
  // One past the end, for a line that was cut off there.
  for (let to = 0; to <= now.length; to++) {
    const score = around.filter((l, i) => alike(l, now[to - PLACE + i])).length;
    const nearer = Math.abs(to - index) < Math.abs(best - index);
    if (score > most || (score === most && score > 0 && nearer)) {
      most = score;
      best = to;
    }
  }
  return Math.max(0, Math.min(best, now.length - 1));
}

/** Old and new side by side; a gap takes the whole width. */
export type Pair = Gap | { left: Row | null; right: Row | null };

export function pairLines(lines: Line[]): Pair[] {
  const out: Pair[] = [];
  let left: Row[] = [];
  let right: Row[] = [];
  const flush = () => {
    for (let i = 0; i < Math.max(left.length, right.length); i++)
      out.push({ left: left[i] ?? null, right: right[i] ?? null });
    left = [];
    right = [];
  };
  let side: Row["kind"] = "same";
  for (const l of lines) {
    if (isGap(l) || l.kind === "same") {
      flush();
      out.push(isGap(l) ? l : { left: l, right: l });
      side = "same";
      continue;
    }
    // A note is about the line before it.
    if (l.kind !== "note") side = l.kind;
    if (side !== "add") left.push(l);
    if (side !== "del") right.push(l);
  }
  flush();
  return out;
}

/** From and to, in characters. */
export type Span = [number, number];

const words = (s: string) => s.match(/[\p{L}\p{N}_]+|\s+|./gsu) ?? [];
/** Longer lines (words of one times words of the other) are not compared. */
const COMPARE_MAX = 40_000;
/** What a common space weighs in letters: enough to decide between equals. */
const SPACE = 1 / 1024;

/** Where the words that are not `kept` stand; a space between two is taken. */
function spansOf(parts: string[], kept: boolean[]): Span[] {
  const out: Span[] = [];
  let at = 0;
  let blank = true;
  parts.forEach((p, i) => {
    const last = out.at(-1);
    if (!kept[i]) {
      if (last && blank) last[1] = at + p.length;
      else out.push([at, at + p.length]);
      blank = true;
    } else if (p.trim()) blank = false;
    at += p.length;
  });
  return out;
}

/** The words that differ in two lines; null when too little is common. */
export function changedWords(
  old: string,
  now: string,
): [Span[], Span[]] | null {
  const [a, b] = [words(old), words(now)];
  if (a.length * b.length > COMPARE_MAX) return null;
  // Longest common subsequence: `best[i][j]` for the ends from i and j.
  const best = Array.from({ length: a.length + 1 }, () =>
    new Array<number>(b.length + 1).fill(0),
  );
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      best[i][j] =
        a[i] === b[j]
          ? best[i + 1][j + 1] + a[i].trim().length + SPACE
          : Math.max(best[i + 1][j], best[i][j + 1]);
  const letters = (s: string) => s.replace(/\s+/g, "").length;
  if (Math.floor(best[0][0]) < Math.max(letters(old), letters(now)) * 0.3)
    return null;
  const [keptA, keptB] = [a.map(() => false), b.map(() => false)];
  for (let i = 0, j = 0; i < a.length && j < b.length; ) {
    if (a[i] === b[j]) {
      keptA[i++] = true;
      keptB[j++] = true;
    } else if (best[i + 1][j] >= best[i][j + 1]) i++;
    else j++;
  }
  return [spansOf(a, keptA), spansOf(b, keptB)];
}

/** Changed words of the lines a change replaces, first with first. */
export function wordSpans(lines: Line[]): Map<Row, Span[]> {
  const out = new Map<Row, Span[]>();
  for (const p of pairLines(lines)) {
    if (isGap(p) || p.left?.kind !== "del" || p.right?.kind !== "add") continue;
    const spans = changedWords(p.left.text, p.right.text);
    if (!spans) continue;
    out.set(p.left, spans[0]);
    out.set(p.right, spans[1]);
  }
  return out;
}

export interface Folder {
  dir: string;
  files: ChangedFile[];
  /** Other people's code: folded at first. */
  foreign: boolean;
}

const FOREIGN = /^(?:.*\/)?(?:vendor|node_modules)(?=\/)/;

export const splitPath = (path: string): [dir: string, name: string] => {
  const at = path.lastIndexOf("/") + 1;
  return [path.slice(0, at), path.slice(at)];
};

/** Files by folder; everything in one `vendor` is one folder, at the end. */
export function byFolder(files: ChangedFile[]): Folder[] {
  const folders = new Map<string, Folder>();
  for (const f of files) {
    const root = FOREIGN.exec(f.path)?.[0];
    const dir = root ? `${root}/` : splitPath(f.path)[0] || "./";
    const folder = folders.get(dir) ?? { dir, files: [], foreign: !!root };
    folder.files.push(f);
    folders.set(dir, folder);
  }
  const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const all = [...folders.values()];
  for (const f of all) f.files.sort((a, b) => order(a.path, b.path));
  return all.sort(
    (a, b) =>
      Number(a.foreign) - Number(b.foreign) ||
      Number(b.dir === "./") - Number(a.dir === "./") ||
      order(a.dir, b.dir),
  );
}
