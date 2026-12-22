import {
  memo,
  type ReactNode,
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
  foldLines,
  followLine,
  isGap,
  type Line,
  type Pair,
  pairLines,
  type Row,
  type Span,
  wordSpans,
} from "../diffRows";
import { colourLines, markTokens, type Token } from "../highlight";
import { plural } from "../plural";
import { useKeys } from "../useKeys";

/** Rows drawn as one block, which the browser may skip while off screen. */
const BLOCK = 100;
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

/** One side of a split row. */
function Half({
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
    <div className={`diff-half ${row.kind}`}>
      <span className="diff-num">{row[side] ?? ""}</span>
      <span className="diff-mark">{MARK[row.kind]}</span>
      <Code row={row} look={look} />
    </div>
  );
}

const UnifiedRow = ({ row, look }: { row: Row; look: Look }) => (
  <div
    className={`diff-line ${row.kind}`}
    data-row={row.index}
    data-change={row.change ?? undefined}
  >
    <span className="diff-num">{row.old ?? ""}</span>
    <span className="diff-num">{row.now ?? ""}</span>
    <span className="diff-mark">{MARK[row.kind]}</span>
    <Code row={row} look={look} />
  </div>
);

const Block = memo(({ rows, look }: { rows: (Line | Pair)[]; look: Look }) => (
  <div className="diff-block">
    {rows.map((r, i) => {
      if (isGap(r))
        // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
        return <Gap key={i} lines={r.gap} />;
      if (!("left" in r))
        // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
        return <UnifiedRow key={i} row={r} look={look} />;
      return (
        <div
          // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
          key={i}
          className="diff-pair"
          data-row={(r.right ?? r.left)?.index}
          data-change={(r.left ?? r.right)?.change ?? undefined}
        >
          <Half row={r.left} side="old" look={look} />
          <Half row={r.right} side="now" look={look} />
        </div>
      );
    })}
  </div>
));

function blocks<T>(rows: T[]): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < rows.length; i += BLOCK)
    out.push(rows.slice(i, i + BLOCK));
  return out;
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

interface Props {
  diff: Diff;
  path: string;
  split: boolean;
  /** Only the changes and a few lines around them. */
  fold: boolean;
  /** Where the reader was; null opens the file at its first change. */
  scroll: number | null;
  onScroll: (top: number) => void;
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
  const lines = useMemo(() => (fold ? foldLines(all) : all), [all, fold]);
  const body = useMemo(
    () =>
      blocks<Line | Pair>(split ? pairLines(lines) : lines).map((b, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: blocks never move
        <Block key={i} rows={b} look={look} />
      )),
    [lines, split, look],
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

  // Once per file: later updates of the diff leave the reader in place.
  const first = useRef(p.scroll);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (first.current !== null) el.scrollTop = first.current;
    else {
      jumped.current = Date.now();
      el.querySelector('[data-change="0"]')?.scrollIntoView({
        block: "center",
      });
    }
  }, []);

  // Another view has other heights: stay at the change.
  const view = `${split} ${fold}`;
  const lastView = useRef(view);
  const showCurrent = useRef(() => {});
  showCurrent.current = () => show(Math.min(current, changes - 1));
  useLayoutEffect(() => {
    if (lastView.current === view) return;
    lastView.current = view;
    showCurrent.current();
  }, [view]);

  // The line at the top of the screen and how far below the edge it starts.
  const place = useRef<{ lines: Line[]; index: number; top: number } | null>(
    null,
  );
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
    place.current = row && {
      lines: all,
      index: Number(row.dataset.row),
      top: row.getBoundingClientRect().top - top,
    };
  };
  const latestMeasure = useRef(measure);
  latestMeasure.current = measure;

  // An edit above the reader moves the text: follow the line that was read.
  useLayoutEffect(() => {
    const el = box.current;
    const was = place.current;
    if (el && was && was.lines !== all) {
      const index = followLine(was.lines, all, was.index);
      const row = el.querySelector(`[data-row="${index}"]`);
      if (row) {
        const { top } = el.getBoundingClientRect();
        el.scrollTop += row.getBoundingClientRect().top - top - was.top;
      }
    }
    latestMeasure.current(!was);
  }, [all]);

  const frame = useRef(0);
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  const onScroll = () => {
    const el = box.current;
    if (!el) return;
    p.onScroll(el.scrollTop);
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
        // biome-ignore lint/a11y/noNoninteractiveTabindex: scrolled with keys
        tabIndex={0}
        aria-label={path}
      >
        {changes === 0 && !diff.cut && (
          <div className="review-note">No changed lines in this file</div>
        )}
        {body}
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
          j k files · [ ] hunks · s split · c changes only
        </span>
      </footer>
    </>
  );
}
