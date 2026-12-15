import { useEffect, useRef } from "react";
import { onSessionsChanged } from "./api";

/** Calls `cb` on every `sessions-changed` event while the component is mounted. */
export function useSessionsChanged(cb: () => void): void {
  const cbRef = useRef(cb);
  useEffect(() => {
    cbRef.current = cb;
  });

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    onSessionsChanged(() => cbRef.current())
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
