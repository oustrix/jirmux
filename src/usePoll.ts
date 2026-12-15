import { useCallback, useEffect, useRef, useState } from "react";
import { toApiError, type ApiError } from "./errors";

export function usePoll<T>(
  fn: () => Promise<T>,
  intervalMs: number,
): {
  data: T | null;
  error: ApiError | null;
  lastOk: Date | null;
  refresh: () => void;
} {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [lastOk, setLastOk] = useState<Date | null>(null);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const inFlight = useRef(false);
  const alive = useRef(true);

  const run = useCallback(async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    try {
      const result = await fnRef.current();
      if (!alive.current) return;
      setData(result);
      setError(null);
      setLastOk(new Date());
    } catch (e) {
      if (!alive.current) return;
      setError(toApiError(e));
    } finally {
      inFlight.current = false;
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    void run();
    const id = setInterval(() => void run(), intervalMs);
    return () => {
      alive.current = false;
      clearInterval(id);
    };
  }, [run, intervalMs]);

  return { data, error, lastOk, refresh: () => void run() };
}
