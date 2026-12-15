import { useCallback, useEffect, useRef, useState } from "react";
import { getSessionSummaries, type SessionSummary } from "./api";
import { useSessionsChanged } from "./useSessionsChanged";

/** Session count/latest activity per task key; one request for the whole board. */
export function useSessionSummaries(
  keys: string[],
): Record<string, SessionSummary> {
  const joined = keys.join("\n");
  const [summaries, setSummaries] = useState<Record<string, SessionSummary>>(
    {},
  );
  const reqId = useRef(0);

  const load = useCallback(() => {
    if (!joined) return;
    const id = ++reqId.current;
    getSessionSummaries(joined.split("\n"))
      .then((s) => id === reqId.current && setSummaries(s))
      .catch(() => {});
  }, [joined]);

  useEffect(load, [load]);
  useSessionsChanged(load);
  return summaries;
}
