import { useCallback, useState, useSyncExternalStore } from "react";

const kept = new Map<string, unknown>();
const listeners = new Set<() => void>();

const subscribe = (cb: () => void) => {
  listeners.add(cb);
  return () => void listeners.delete(cb);
};

/**
 * State that outlives the component, by `key`: drafts and half-given answers
 * must survive leaving a page. A setter still held by a component that is gone
 * changes what is shown now.
 */
export function useKept<T>(
  key: string,
  initial: T,
): [T, (v: T | ((old: T) => T)) => void] {
  const [first] = useState(initial);
  const read = useCallback(
    () => (kept.has(key) ? (kept.get(key) as T) : first),
    [key, first],
  );
  const value = useSyncExternalStore(subscribe, read);
  const set = useCallback(
    (v: T | ((old: T) => T)) => {
      kept.set(key, v instanceof Function ? v(read()) : v);
      for (const cb of listeners) cb();
    },
    [key, read],
  );
  return [value, set];
}

/** For tests. */
export const forgetKept = () => kept.clear();
