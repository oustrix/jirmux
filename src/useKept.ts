import { useCallback, useState } from "react";

const kept = new Map<string, unknown>();

/**
 * State that outlives the component, by `key`: drafts and half-given answers
 * must survive leaving a page. The key must not change while mounted.
 */
export function useKept<T>(key: string, initial: T): [T, (v: T) => void] {
  const [value, setValue] = useState<T>(() =>
    kept.has(key) ? (kept.get(key) as T) : initial,
  );
  const set = useCallback(
    (v: T) => {
      kept.set(key, v);
      setValue(v);
    },
    [key],
  );
  return [value, set];
}

/** For tests. */
export const forgetKept = () => kept.clear();
