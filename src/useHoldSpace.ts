import { type KeyboardEvent, type RefObject, useEffect, useRef } from "react";

/** A shorter press is a space. */
const HOLD_MS = 400;

interface Actions {
  /** The field goes back to what it was before the press. */
  restore: (text: string, from: number, to: number) => void;
  start: () => void;
  stop: () => void;
  cancel: () => void;
}

/**
 * Holding Space in a text field. The space is typed at once, so that quick
 * typing is never late, and taken back when the key turns out to be held.
 */
export function useHoldSpace(
  field: RefObject<HTMLTextAreaElement | null>,
  /** Something else goes on: Space is only a space. */
  off: boolean,
  disabled: boolean,
  actions: Actions,
) {
  const latest = useRef(actions);
  latest.current = actions;
  const timer = useRef<number | undefined>(undefined);
  const holding = useRef(false);

  const forget = () => clearTimeout(timer.current);
  /** The key is up, or nobody will tell when it is. */
  const release = (then: () => void) => {
    forget();
    if (!holding.current) return;
    holding.current = false;
    then();
  };
  // A field that is disabled may tell neither `keyup` nor `blur`.
  // biome-ignore lint/correctness/useExhaustiveDependencies: only when it changes
  useEffect(() => {
    if (disabled) release(latest.current.stop);
  }, [disabled]);
  useEffect(() => () => clearTimeout(timer.current), []);

  return {
    /** Whether the key needs nothing else. */
    onKeyDown: (e: KeyboardEvent): boolean => {
      const plain = !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey;
      if (e.code !== "Space" || !plain) {
        // The next letter goes down before Space is up: quick typing.
        forget();
        return false;
      }
      if (e.repeat) {
        e.preventDefault();
        return true;
      }
      const el = field.current;
      if (!el || off) return false;
      const { value, selectionStart, selectionEnd } = el;
      forget();
      timer.current = window.setTimeout(() => {
        holding.current = true;
        const before = value.slice(0, selectionStart);
        const after = value.slice(selectionEnd);
        // macOS makes a period of the second space in a row.
        const period = `${before.replace(/ $/, ".")} ${after}`;
        // Else something else was put in meanwhile, as a message that was not
        // sent: it stays.
        if (el.value === `${before} ${after}` || el.value === period)
          latest.current.restore(value, selectionStart, selectionEnd);
        latest.current.start();
      }, HOLD_MS);
      return true;
    },
    onKeyUp: (e: KeyboardEvent) => {
      if (e.code === "Space") release(latest.current.stop);
    },
    /** No `keyup` comes after that. */
    onBlur: () => release(latest.current.cancel),
  };
}
