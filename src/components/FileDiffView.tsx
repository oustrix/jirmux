import {
  createContext,
  type MouseEvent,
  memo,
  type ReactNode,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { Diff } from "../api";
import {
  countChanges,
  diffLines,
  findSpot,
  foldLines,
  isGap,
  type Line,
  type Pair,
  pairLines,
  type Row,
  type Span,
  type Spot,
  spotAt,
  wordSpans,
} from "../diffRows";
import { colourLines, markTokens, type Token } from "../highlight";
import { plural } from "../plural";
import {
  type Anchor,
  anchorAt,
  type Comment,
  type Place as LineNumbers,
  linesIn,
  locate,
  placeOf,
  type Range,
  withDraft,
} from "../review";
import { useKeys } from "../useKeys";
import ReviewNote, { type FileReview } from "./ReviewNote";

/** Scrolling done by a jump, not by the user, ends within this time. */
const JUMP_MS = 150;

interface Look {
  colours: Map<Row, Token[]>;
  spans: Map<Row, Span[]>;
}

const MARK = { add: "+", del: "−", same: "", note: "" };

function Code({ row, look }: { row: Row; look: Look }) {
  const tokens = look.colours.get(row) ?? [{ cls: "", text: row.text }];
  return (
    <span className="diff-code">
      {markTokens(tokens, look.spans.get(row) ?? []).map((t, i) => (
        <span
          // biome-ignore lint/suspicious/noArrayIndexKey: tokens never move
          key={i}
          className={`${t.cls}${t.marked ? " word" : ""}` || undefined}
        >
          {t.text}
        </span>
      ))}
    </span>
  );
}

const Gap = ({ lines }: { lines: number }) => (
  <div className="diff-gap">{plural(lines, "unchanged line")}</div>
);

/** For the comments; git's own notes have none. */
const lineOf = (row: Row) => (row.kind === "note" ? undefined : row.index);

/** One side of a split row. */
const Half = memo(function Half({
  row,
  side,
  look,
}: {
  row: Row | null;
  side: "old" | "now";
  look: Look;
}) {
  if (!row) return <div className="diff-half none" />;
  return (
    <div
      className={`diff-half ${row.kind}`}
      data-line={lineOf(row)}
      data-side={side}
    >
      <span className="diff-num">{row[side] ?? ""}</span>
      <span className="diff-mark">{MARK[row.kind]}</span>
      <Code row={row} look={look} />
    </div>
  );
});

const UnifiedRow = memo(({ row, look }: { row: Row; look: Look }) => (
  <div
    className={`diff-line ${row.kind}`}
    data-row={row.index}
    data-line={lineOf(row)}
    data-change={row.change ?? undefined}
  >
    <span className="diff-num">{row.old ?? ""}</span>
    <span className="diff-num">{row.now ?? ""}</span>
    <span className="diff-mark">{MARK[row.kind]}</span>
    <Code row={row} look={look} />
  </div>
));

/** A comment and its lines in this diff; null when they are gone. */
interface Placed {
  comment: Comment;
  range: Range | null;
  place: LineNumbers;
  /** By `index`; empty when they are gone. */
  lines: number[];
}

/** A context, so that typing draws the editor again and not the lines. */
const ReviewContext = createContext<FileReview | null>(null);

function NoteHere({ comment, range, place }: Placed) {
  const review = useContext(ReviewContext);
  return (
    review && (
      <ReviewNote
        comment={comment}
        place={place}
        gone={!range}
        review={review}
      />
    )
  );
}

/** The lines a row shows, by `index`. */
const shownIn = (r: Line | Pair): (number | undefined)[] =>
  isGap(r) ? [] : "left" in r ? [r.left?.index, r.right?.index] : [r.index];

const AnyRow = memo(function AnyRow({
  row: r,
  look,
}: {
  row: Line | Pair;
  look: Look;
}) {
  if (isGap(r)) return <Gap lines={r.gap} />;
  if (!("left" in r)) return <UnifiedRow row={r} look={look} />;
  const first = r.left ?? r.right;
  return (
    <div
      className="diff-pair"
      data-row={first?.index}
      data-change={first?.change ?? undefined}
    >
      <Half row={r.left} side="old" look={look} />
      <Half row={r.right} side="now" look={look} />
    </div>
  );
});

// Every row is laid out, also off screen: heights guessed with
// `content-visibility` make WebKit scroll to the wrong place.
const Rows = memo(
  ({
    rows,
    look,
    notes,
  }: {
    rows: (Line | Pair)[];
    look: Look;
    notes: Placed[];
  }) => {
    const ends = new Map<number, Placed[]>();
    for (const n of notes)
      if (n.range) ends.set(n.range.to, [...(ends.get(n.range.to) ?? []), n]);
    const draw = (n: Placed) => <NoteHere key={n.comment.id} {...n} />;
    return (
      <div>
        {/* One list: an editor that moves in it keeps the focus. */}
        {[
          ...notes.filter((n) => !n.range).map(draw),
          ...rows.flatMap((r, i) => [
            // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
            <AnyRow key={i} row={r} look={look} />,
            ...[...new Set(shownIn(r))]
              .flatMap((l) => (l !== undefined && ends.get(l)) || [])
              .map(draw),
          ]),
        ]}
      </div>
    );
  },
);

/** The line at the top of the screen, and how far below the edge it starts. */
export interface Place {
  spot: Spot;
  top: number;
}

/** Scrolls so that the line of `place` is where it was. */
function restore(el: HTMLElement, { spot, top }: Place, lines: Line[]): void {
  const index = findSpot(spot, lines);
  // One that is folded away or stands beside another: the last one before it.
  let row: HTMLElement | null = null;
  for (const r of el.querySelectorAll<HTMLElement>("[data-row]")) {
    if (row && Number(r.dataset.row) > index) break;
    row = r;
  }
  if (!row) return;
  const edge = el.getBoundingClientRect().top;
  el.scrollTop += row.getBoundingClientRect().top - edge - top;
}

/** The last of the elements, which go down the page, that starts above `y`. */
function lastAbove(
  el: HTMLElement,
  selector: string,
  y: number,
): HTMLElement | null {
  const rows = el.querySelectorAll<HTMLElement>(selector);
  // Halving: a new file may have thousands of changed lines.
  let [from, to] = [0, rows.length];
  while (from < to) {
    const mid = (from + to) >> 1;
    if (rows[mid].getBoundingClientRect().top > y) to = mid;
    else from = mid + 1;
  }
  return rows[from - 1] ?? null;
}

type Side = LineNumbers["side"];

/** Lines being picked with the mouse; `side` in the split view. */
interface Drag extends Range {
  side: Side | undefined;
}

/** The line of the diff under the mouse, on the side the drag began. */
function lineUnder(target: Element, side: Side | undefined): number | null {
  let row = target.closest<HTMLElement>("[data-line]");
  if (row && side && row.dataset.side !== side)
    row =
      row.parentElement?.querySelector<HTMLElement>(
        `[data-line][data-side="${side}"]`,
      ) ?? null;
  return row ? Number(row.dataset.line) : null;
}

const ordered = ({ from, to }: Range): Range => ({
  from: Math.min(from, to),
  to: Math.max(from, to),
});

/**
 * Marks the picked and the commented lines. By hand: drawing thousands of
 * rows for every line the mouse goes over is slow.
 */
function markLines(el: HTMLElement, drag: Drag | null, notes: Placed[]): void {
  const picked = drag && ordered(drag);
  // An unchanged line of the split view stands on both sides: only the one
  // the comment was made on is marked.
  const on = (side: Side) =>
    new Set(notes.flatMap((n) => (n.place.side === side ? n.lines : [])));
  const noted = { old: on("old"), now: on("now") };
  for (const row of el.querySelectorAll<HTMLElement>("[data-line]")) {
    const line = Number(row.dataset.line);
    const { side, mark: before } = row.dataset;
    const twice = side && row.classList.contains("same");
    const sides: Side[] = twice ? [side as Side] : ["old", "now"];
    const isNoted = sides.some((s) => noted[s].has(line));
    const mark =
      picked && picked.from <= line && line <= picked.to && side === drag.side
        ? "picked"
        : isNoted
          ? "noted"
          : undefined;
    if (mark === before) continue;
    if (mark) row.dataset.mark = mark;
    else delete row.dataset.mark;
  }
}

interface Props {
  diff: Diff;
  path: string;
  split: boolean;
  /** Only the changes and a few lines around them. */
  fold: boolean;
  /** Where the reader was; null opens the file at its first change. */
  place: Place | null;
  onPlace: (p: Place) => void;
  review: FileReview;
  /** Lines were picked for a new comment. */
  onComment: (a: Anchor) => void;
  /** Shown on the left of the status line. */
  children?: ReactNode;
}

/** The changed file: its lines, and the status line under them. */
export default function FileDiffView(p: Props) {
  const box = useRef<HTMLDivElement>(null);
  const [current, setCurrent] = useState(0);
  const jumped = useRef(0);
  const { diff, path, split, fold } = p;
  const all = useMemo(() => diffLines(diff), [diff]);
  const changes = useMemo(() => countChanges(all), [all]);
  const look = useMemo<Look>(
    () => ({ colours: colourLines(all, path), spans: wordSpans(all) }),
    [all, path],
  );
  const { comments, draft } = p.review;
  const written = withDraft(comments, draft);
  // Typing moves nothing, nor does editing one that has its place already.
  const newId = written === comments ? null : draft?.id;
  // biome-ignore lint/correctness/useExhaustiveDependencies: see above
  const notes = useMemo<Placed[]>(
    () =>
      written.map((comment) => {
        const range = locate(comment, all);
        return {
          comment,
          range,
          place: placeOf(comment, range, all),
          lines: range ? linesIn(comment, range, all) : [],
        };
      }),
    [all, comments, newId],
  );
  const lines = useMemo(() => {
    if (!fold) return all;
    const keep = new Set<number>();
    for (const { range } of notes)
      if (range) for (let i = range.from; i <= range.to; i++) keep.add(i);
    return foldLines(all, undefined, keep);
  }, [all, fold, notes]);
  const rows = useMemo(
    () => (split ? pairLines(lines) : lines),
    [lines, split],
  );

  const show = (change: number) => {
    const row = box.current?.querySelector(`[data-change="${change}"]`);
    if (!row) return;
    jumped.current = Date.now();
    row.scrollIntoView({ block: "center" });
    setCurrent(change);
  };
  const jump = (by: 1 | -1) =>
    show(Math.min(Math.max(current + by, 0), changes - 1));
  useKeys({ BracketRight: () => jump(1), BracketLeft: () => jump(-1) });

  // The diff on screen, null before the first one is.
  const drawn = useRef<Line[] | null>(null);
  const place = useRef(p.place);
  const measure = (keepCurrent: boolean) => {
    const el = box.current;
    if (!el) return;
    const { top, height } = el.getBoundingClientRect();
    if (!keepCurrent) {
      const changed = lastAbove(el, "[data-change]", top + height / 2);
      setCurrent(Number(changed?.dataset.change ?? 0));
    }
    // A fold may be the first thing on screen: then the line under it.
    const row =
      lastAbove(el, "[data-row]", top) ??
      el.querySelector<HTMLElement>("[data-row]");
    if (!row) return;
    place.current = {
      spot: spotAt(all, Number(row.dataset.row)),
      top: row.getBoundingClientRect().top - top,
    };
    p.onPlace(place.current);
  };
  const latestMeasure = useRef(measure);
  latestMeasure.current = measure;

  // An edit above the reader moves the text: follow the line that was read,
  // also when it was made while another file or tab was open.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || drawn.current === all) return;
    const opening = drawn.current === null;
    drawn.current = all;
    const known = place.current;
    if (known) restore(el, known, all);
    else {
      jumped.current = Date.now();
      el.querySelector('[data-change="0"]')?.scrollIntoView({
        block: "center",
      });
    }
    latestMeasure.current(opening && !known);
  }, [all]);

  const drag = useRef<Drag | null>(null);
  // An update gives the lines other numbers: what was being picked is let go.
  // biome-ignore lint/correctness/useExhaustiveDependencies: see above
  useLayoutEffect(() => {
    return () => {
      drag.current = null;
    };
  }, [all]);
  const mark = () => box.current && markLines(box.current, drag.current, notes);
  // biome-ignore lint/correctness/useExhaustiveDependencies: after the rows are drawn
  useLayoutEffect(() => void mark(), [rows, notes]);
  const onMouseDown = (e: MouseEvent) => {
    const row = (e.target as Element)
      .closest(".diff-num")
      ?.closest<HTMLElement>("[data-line]");
    if (!row || e.button !== 0 || e.ctrlKey) return;
    const line = Number(row.dataset.line);
    // Selects no text on the way.
    e.preventDefault();
    const side = row.dataset.side as Side | undefined;
    drag.current = { from: line, to: line, side };
    mark();
    const over = (e: Event) => {
      const now = drag.current && lineUnder(e.target as Element, side);
      if (!drag.current || now === null || now === drag.current.to) return;
      drag.current.to = now;
      mark();
    };
    const drop = () => {
      window.removeEventListener("mouseover", over);
      const range = drag.current;
      if (!range) return;
      drag.current = null;
      mark();
      const anchor = anchorAt(all, ordered(range), side);
      if (anchor) p.onComment(anchor);
    };
    window.addEventListener("mouseover", over);
    window.addEventListener("mouseup", drop, { once: true });
  };

  // Another view has other heights.
  const view = `${split} ${fold}`;
  const lastView = useRef(view);
  useLayoutEffect(() => {
    if (lastView.current === view) return;
    lastView.current = view;
    if (box.current && place.current) restore(box.current, place.current, all);
    latestMeasure.current(false);
  }, [view, all]);

  const frame = useRef(0);
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  const onScroll = () => {
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(() => {
      // A jump near an end cannot bring its change to the middle.
      latestMeasure.current(Date.now() - jumped.current < JUMP_MS);
    });
  };

  return (
    <>
      <section
        className="review-lines"
        ref={box}
        onScroll={onScroll}
        onMouseDown={onMouseDown}
        // biome-ignore lint/a11y/noNoninteractiveTabindex: scrolled with keys
        tabIndex={0}
        aria-label={path}
      >
        {changes === 0 && !diff.cut && (
          <div className="review-note">No changed lines in this file</div>
        )}
        <ReviewContext value={p.review}>
          <Rows rows={rows} look={look} notes={notes} />
        </ReviewContext>
        {diff.cut && (
          <div className="review-note">
            {lines.length ? "… the rest is cut off" : "Too long to show"}
          </div>
        )}
      </section>
      <footer className="review-status">
        {p.children}
        {changes > 0 && (
          <span>
            hunk {Math.min(current, changes - 1) + 1}/{changes}
          </span>
        )}
        <span className="review-keys">
          j k files · [ ] hunks · s split · c changes only · v viewed
        </span>
      </footer>
    </>
  );
}
