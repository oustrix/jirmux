import { useCallback, useEffect, useRef, useState } from "react";
import {
  type AnalysisState,
  type AnalysisSummary,
  getAnalysisStates,
  onAnalysisProgress,
} from "./api";
import { useTauriEvent } from "./useTauriEvent";

/** Analysis status per task key: one request per key set, then event updates. */
export function useAnalysisStates(
  keys: string[],
): Record<string, AnalysisSummary> {
  const joined = keys.join("\n");
  const [states, setStates] = useState<Record<string, AnalysisSummary>>({});
  const reqId = useRef(0);

  const load = useCallback(() => {
    if (!joined) return;
    const id = ++reqId.current;
    getAnalysisStates()
      .then((s) => id === reqId.current && setStates(s))
      .catch(() => {});
  }, [joined]);

  useEffect(load, [load]);
  useTauriEvent(
    onAnalysisProgress,
    useCallback((s: AnalysisState) => {
      // An event is newer than any load still in flight.
      reqId.current++;
      setStates((prev) => ({
        ...prev,
        [s.key]: {
          status: s.status,
          outdated: s.outdated,
          has_result: s.status === "done" || !!prev[s.key]?.has_result,
        },
      }));
    }, []),
  );
  return states;
}
