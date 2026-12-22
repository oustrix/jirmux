import {
  memo,
  type ReactNode,
  type RefObject,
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

const Unified = memo(({ lines, look }: { lines: Line[]; look: Look }) => (
  <div className="diff-block">
    {lines.map((l, i) =>
      isGap(l) ? (
        // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
        <Gap key={i} lines={l.gap} />
      ) : (
        <div
          // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
          key={i}
          className={`diff-line ${l.kind}`}
          data-change={l.change ?? undefined}
        >
          <span className="diff-num">{l.old ?? ""}</span>
          <span className="diff-num">{l.now ?? ""}</span>
          <span className="diff-mark">{MARK[l.kind]}</span>
          <Code row={l} look={look} />
        </div>
      ),
    )}
  </div>
));

const Split = memo(({ pairs, look }: { pairs: Pair[]; look: Look }) => (
  <div className="diff-block">
    {pairs.map((p, i) =>
      isGap(p) ? (
        // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
        <Gap key={i} lines={p.gap} />
      ) : (
        <div
          // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
          key={i}
          className="diff-pair"
          data-change={(p.left ?? p.right)?.change ?? undefined}
        >
          <Half row={p.left} side="old" look={look} />
          <Half row={p.right} side="now" look={look} />
        </div>
      ),
    )}
  </div>
));

function blocks<T>(rows: T[]): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < rows.length; i += BLOCK)
    out.push(rows.slice(i, i + BLOCK));
  return out;
}

/** Moves between the changes of the file on screen. */
export type Jump = (by: 1 | -1) => void;

interface Props {
  diff: Diff;
  path: string;
  split: boolean;
  /** Only the changes and a few lines around them. */
  fold: boolean;
  /** Where the reader was; null opens the file at its first change. */
  scroll: number | null;
  onScroll: (top: number) => void;
  jump: RefObject<Jump | null>;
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
      split
        ? blocks(pairLines(lines)).map((b, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: blocks never move
            <Split key={i} pairs={b} look={look} />
          ))
        : blocks(lines).map((b, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: blocks never move
            <Unified key={i} lines={b} look={look} />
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
  p.jump.current = (by) =>
    show(Math.min(Math.max(current + by, 0), changes - 1));

  // Once per file: later updates of the diff leave the reader in place.
  const first = useRef(p.scroll);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (first.current !== null) el.scrollTop = first.current;
    else
      el.querySelector('[data-change="0"]')?.scrollIntoView({
        block: "center",
      });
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

  const frame = useRef(0);
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  const onScroll = () => {
    const el = box.current;
    if (!el) return;
    p.onScroll(el.scrollTop);
    if (Date.now() - jumped.current < JUMP_MS) return;
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(() => {
      const middle = el.getBoundingClientRect().top + el.clientHeight / 2;
      let at = 0;
      for (const row of el.querySelectorAll<HTMLElement>("[data-change]")) {
        if (row.getBoundingClientRect().top > middle) break;
        at = Number(row.dataset.change);
      }
      setCurrent(at);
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
        {changes === 0 && (
          <div className="review-note">No changed lines in this file</div>
        )}
        {body}
        {diff.cut && <div className="review-note">… the rest is cut off</div>}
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
