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
    getAnalysisStates(joined.split("\n"))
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
      setStates((prev) => {
        const old = prev[s.key];
        const next = {
          status: s.status,
          outdated: s.outdated,
          has_result: s.status === "done" || !!old?.has_result,
        };
        // Progress ticks change nothing here: keep the object, and the cards' memo.
        if (
          old &&
          old.status === next.status &&
          old.outdated === next.outdated &&
          old.has_result === next.has_result
        )
          return prev;
        return { ...prev, [s.key]: next };
      });
    }, []),
  );
  return states;
}
