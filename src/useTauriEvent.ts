import { useEffect, useRef } from "react";

type Subscribe<T> = (cb: (payload: T) => void) => Promise<() => void>;

/**
 * Calls `cb` on every event `subscribe` delivers while the component is
 * mounted; the latest `cb` is used, the subscription is made once.
 */
export function useTauriEvent<T>(
  subscribe: Subscribe<T>,
  cb: (payload: T) => void,
): void {
  const cbRef = useRef(cb);
  useEffect(() => {
    cbRef.current = cb;
  });

  // biome-ignore lint/correctness/useExhaustiveDependencies: subscribe once per mount
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    subscribe((p) => cbRef.current(p))
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);
}
