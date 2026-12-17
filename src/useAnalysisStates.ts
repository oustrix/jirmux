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
  // Keys updated by events since the latest load started: they are newer.
  const fresh = useRef(new Set<string>());

  const load = useCallback(() => {
    if (!joined) return;
    const id = ++reqId.current;
    fresh.current = new Set();
    getAnalysisStates()
      .then((s) => {
        if (id !== reqId.current) return;
        const newer = fresh.current;
        setStates((prev) => {
          const next = { ...s };
          for (const k of newer) if (prev[k]) next[k] = prev[k];
          return next;
        });
      })
      .catch(() => {});
  }, [joined]);

  useEffect(load, [load]);
  useTauriEvent(
    onAnalysisProgress,
    useCallback((s: AnalysisState) => {
      fresh.current.add(s.key);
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
