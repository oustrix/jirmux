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
  actions: Actions,
) {
  const latest = useRef(actions);
  latest.current = actions;
  const timer = useRef<number | undefined>(undefined);
  const holding = useRef(false);

  const forget = () => {
    clearTimeout(timer.current);
    timer.current = undefined;
  };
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
        timer.current = undefined;
        holding.current = true;
        latest.current.restore(value, selectionStart, selectionEnd);
        latest.current.start();
      }, HOLD_MS);
      return true;
    },
    onKeyUp: (e: KeyboardEvent) => {
      if (e.code !== "Space") return;
      forget();
      if (!holding.current) return;
      holding.current = false;
      latest.current.stop();
    },
    /** No `keyup` comes after that. */
    onBlur: () => {
      forget();
      if (!holding.current) return;
      holding.current = false;
      latest.current.cancel();
    },
  };
}
