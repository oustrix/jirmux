import { useCallback, useLayoutEffect, useState } from "react";

const kept = new Map<string, unknown>();
const listeners = new Set<() => void>();

/**
 * State that outlives the component, by `key`: drafts and half-given answers
 * must survive leaving a page. The key must not change while mounted. A setter
 * still held by a component that is gone changes what is shown now.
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
  const [value, setValue] = useState(read);
  // Before the first paint: `useSyncExternalStore` listens a moment later, and
  // what is typed until then would not show.
  useLayoutEffect(() => {
    const changed = () => setValue(read);
    listeners.add(changed);
    return () => void listeners.delete(changed);
  }, [read]);
  const set = useCallback(
    (v: T | ((old: T) => T)) => {
      kept.set(key, v instanceof Function ? v(read()) : v);
      for (const changed of listeners) changed();
    },
    [key, read],
  );
  return [value, set];
}

/** For tests. */
export const forgetKept = () => kept.clear();
