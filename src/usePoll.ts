import { useCallback, useEffect, useRef, useState } from "react";
import { type ApiError, toApiError } from "./errors";

/**
 * Calls `fn` now and every `intervalMs`, one request at a time; a failure
 * keeps the last data. While there is no data and the current error matches
 * `pauseOn`, interval requests are skipped: such an error only goes away
 * through `refresh()`. A poll that has data keeps polling regardless.
 * While not `active` nothing is polled; becoming active asks at once.
 * `refresh()` clears the current error and makes sure the next answer applied
 * comes from a request started after the call: an answer already in flight is
 * dropped and a new request follows it.
 */
export function usePoll<T>(
  fn: () => Promise<T>,
  intervalMs: number,
  {
    pauseOn,
    active = true,
  }: { pauseOn?: (e: ApiError) => boolean; active?: boolean } = {},
): {
  data: T | null;
  error: ApiError | null;
  lastOk: Date | null;
  refresh: () => void;
} {
  const [data, setDataState] = useState<T | null>(null);
  const hasData = useRef(false);
  const setData = useCallback((v: T) => {
    hasData.current = true;
    setDataState(v);
  }, []);
  const [error, setErrorState] = useState<ApiError | null>(null);
  const errorRef = useRef<ApiError | null>(null);
  const setError = useCallback((e: ApiError | null) => {
    errorRef.current = e;
    setErrorState(e);
  }, []);
  const pauseOnRef = useRef(pauseOn);
  pauseOnRef.current = pauseOn;
  const [lastOk, setLastOk] = useState<Date | null>(null);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const inFlight = useRef(false);
  // Bumped by refresh(): answers to requests started earlier are dropped.
  const gen = useRef(0);
  const again = useRef(false);
  const alive = useRef(true);

  const run = useCallback(async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    try {
      do {
        again.current = false;
        const g = gen.current;
        let result: { ok: true; v: T } | { ok: false; e: ApiError };
        try {
          result = { ok: true, v: await fnRef.current() };
        } catch (e) {
          result = { ok: false, e: toApiError(e) };
        }
        if (!alive.current) return;
        // Stale answer (refresh() ran meanwhile): drop it. The loop goes on
        // only because refresh() set `again`, so a fresh request follows.
        if (g !== gen.current) continue;
        if (result.ok) {
          setData(result.v);
          setError(null);
          setLastOk(new Date());
        } else {
          setError(result.e);
        }
      } while (again.current);
    } finally {
      inFlight.current = false;
    }
  }, [setData, setError]);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!active) return;
    void run();
    const id = setInterval(() => {
      const e = errorRef.current;
      if (!hasData.current && e && pauseOnRef.current?.(e)) return;
      void run();
    }, intervalMs);
    return () => clearInterval(id);
  }, [run, intervalMs, active]);

  const refresh = useCallback(() => {
    gen.current++;
    again.current = true;
    setError(null);
    void run();
  }, [run, setError]);

  return { data, error, lastOk, refresh };
}
