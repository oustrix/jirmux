import { useCallback, useEffect, useRef, useState } from "react";
import { type ApiError, toApiError } from "./errors";

export type SaveStatus = "idle" | "saving" | "saved" | "error";

const SAVED_MS = 1500;

/**
 * Runs `send` one request at a time. Values submitted while a request is in
 * flight collapse to the latest one, which is sent when the current finishes.
 */
export function useSerialSave<T>(send: (v: T) => Promise<void>): {
  submit: (v: T) => void;
  status: SaveStatus;
  error: ApiError | null;
} {
  const [status, setStatus] = useState<SaveStatus>("idle");
  const [error, setError] = useState<ApiError | null>(null);
  const sendRef = useRef(send);
  sendRef.current = send;
  const inFlight = useRef(false);
  const pending = useRef<{ v: T } | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearTimeout(timer.current);
    };
  }, []);

  const drain = useCallback(async () => {
    inFlight.current = true;
    let failure: ApiError | null = null;
    while (pending.current) {
      const { v } = pending.current;
      pending.current = null;
      try {
        await sendRef.current(v);
        failure = null;
      } catch (e) {
        failure = toApiError(e);
      }
    }
    inFlight.current = false;
    if (!mounted.current) return;
    setError(failure);
    if (failure) {
      setStatus("error");
      return;
    }
    setStatus("saved");
    timer.current = setTimeout(() => setStatus("idle"), SAVED_MS);
  }, []);

  const submit = useCallback(
    (v: T) => {
      pending.current = { v };
      clearTimeout(timer.current);
      setStatus("saving");
      if (!inFlight.current) void drain();
    },
    [drain],
  );

  return { submit, status, error };
}
