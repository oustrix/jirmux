import {
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
} from "react";

export interface Page<Id extends string> {
  id: Id;
  node: ReactNode;
  /** Mounted, but takes no place in the strip. */
  hidden?: boolean;
}

interface Props<Id extends string> {
  pages: Page<Id>[];
  current: Id;
  /** A swipe brought another page closer than the current one. */
  onChange: (id: Id) => void;
  /** The strip came to rest exactly on a page. */
  onSettle: (id: Id) => void;
}

/** Without a `scroll` for this long, a move started here has stopped. */
export const STALLED_MS = 120;

/**
 * Full-width pages side by side, switched with a two-finger swipe: a strip
 * with scroll snapping, so the pages follow the fingers. An element with
 * `data-no-swipe` inside keeps the strip in place (see styles.css).
 */
export default function Pager<Id extends string>(p: Props<Id>) {
  const ref = useRef<HTMLDivElement>(null);
  const ids = p.pages.filter((x) => !x.hidden).map((x) => x.id);
  const index = ids.indexOf(p.current);
  const latest = useRef({ p, ids, index });
  latest.current = { p, ids, index };
  // The page a move started here is heading to: the pages it passes are not
  // the user's choice. The fingers take over at any moment.
  const target = useRef<number | null>(null);
  const watchdog = useRef<ReturnType<typeof setTimeout>>(undefined);
  // The page nearest to the strip's position, by id: indexes shift when
  // pages come and go.
  const at = useRef<Id | null>(null);
  // The ids of the pages rendered last.
  const shown = useRef("");

  /** Reads the position: which page is near, and whether the strip rests. */
  const track = useCallback(() => {
    const el = ref.current;
    if (!el || el.clientWidth === 0) return;
    const { p, ids } = latest.current;
    const nearest = Math.round(el.scrollLeft / el.clientWidth);
    const id = ids[nearest];
    if (id === undefined) return;
    at.current = id;
    // To the last pixel: pages that change on arrival cut WebKit's snapping
    // short, and the strip would stay a pixel off.
    const atRest = Math.abs(el.scrollLeft - nearest * el.clientWidth) < 1;
    if (target.current !== null) {
      if (!atRest || nearest !== target.current) return;
      target.current = null;
    }
    if (id !== p.current) p.onChange(id);
    if (atRest) p.onSettle(id);
  }, []);

  /**
   * Makes sure a move started here arrives. WebKit may drop it for a snap or
   * for a late frame of the animation before it, and a move to where the
   * strip already is fires no `scroll`. The position is set at once: WebKit
   * can take a second smooth scroll for done and skip it.
   */
  const watch = useCallback(() => {
    clearTimeout(watchdog.current);
    watchdog.current = setTimeout(() => {
      track();
      const el = ref.current;
      if (!el || el.clientWidth === 0 || target.current === null) return;
      el.scrollLeft = target.current * el.clientWidth;
      watch();
    }, STALLED_MS);
  }, [track]);
  useEffect(() => () => clearTimeout(watchdog.current), []);

  /** Puts the strip on the current page at once. */
  const jump = useCallback(() => {
    const el = ref.current;
    if (!el) return;
    const { p, index } = latest.current;
    target.current = index;
    at.current = p.current;
    el.scrollLeft = index * el.clientWidth;
    watch();
  }, [watch]);

  // Runs on every render, cheap when nothing moved.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || index < 0) return;
    const key = ids.join();
    const changed = shown.current !== key;
    shown.current = key;
    const from = at.current === null ? -1 : ids.indexOf(at.current);
    if (from < 0) {
      // The first render, or the page on screen is gone.
      jump();
      return;
    }
    // Pages to the left may have come or gone. Otherwise the fingers own
    // the position.
    if (changed && target.current === null)
      el.scrollLeft = from * el.clientWidth;
    if ((target.current ?? from) !== index) {
      target.current = index;
      const reduced = window.matchMedia?.(
        "(prefers-reduced-motion: reduce)",
      ).matches;
      el.scrollTo({
        left: index * el.clientWidth,
        behavior: reduced ? "instant" : "smooth",
      });
      watch();
    }
  });

  // Resize events come before scroll events of the same frame, so the new
  // width is never read against the old position.
  useEffect(() => {
    window.addEventListener("resize", jump);
    return () => window.removeEventListener("resize", jump);
  }, [jump]);

  return (
    <div
      className="pager"
      ref={ref}
      onScroll={() => {
        track();
        if (target.current !== null) watch();
      }}
      onWheel={(e) => {
        if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) target.current = null;
      }}
    >
      {p.pages.map((page) => (
        <div
          className="page"
          key={page.id}
          hidden={page.hidden}
          inert={page.id !== p.current}
        >
          {page.node}
        </div>
      ))}
    </div>
  );
}
