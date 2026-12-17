import { useCallback, useEffect, useRef, useState } from "react";
import { type ApiError, toApiError } from "./errors";

export type SaveStatus = "idle" | "saving" | "saved" | "error";

const SAVED_MS = 1500;

export type SendContext = {
  /** False once a newer value was submitted or `supersede()` was called. */
  isLatest: () => boolean;
};

/**
 * Runs `send` one request at a time. Values submitted while a request is in
 * flight collapse to the latest one, which is sent when the current finishes.
 *
 * With `key`, `submit` skips (and returns false for) a value whose key equals
 * the latest one while that is queued or in flight; with `skipIfFailed` it
 * also skips a value whose key is that of the last failed send.
 */
export function useSerialSave<T>(
  send: (v: T, ctx: SendContext) => Promise<void>,
  { key }: { key?: (v: T) => string } = {},
): {
  submit: (v: T, opts?: { skipIfFailed?: boolean }) => boolean;
  /** Makes everything submitted so far outdated; returns `isLatest` for the caller's own request. */
  supersede: () => () => boolean;
  status: SaveStatus;
  error: ApiError | null;
} {
  const [status, setStatus] = useState<SaveStatus>("idle");
  const [error, setError] = useState<ApiError | null>(null);
  const sendRef = useRef(send);
  sendRef.current = send;
  const keyRef = useRef(key);
  keyRef.current = key;
  const inFlight = useRef(false);
  const pending = useRef<{ v: T; gen: number; key?: string } | null>(null);
  // Bumped by every accepted submit and by supersede().
  const gen = useRef(0);
  // Key of the latest value while it is queued or in flight.
  const latestKey = useRef<string | undefined>(undefined);
  const failedKey = useRef<string | undefined>(undefined);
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
      const job = pending.current;
      pending.current = null;
      const isLatest = () => job.gen === gen.current;
      try {
        await sendRef.current(job.v, { isLatest });
        failure = null;
        if (failedKey.current === job.key) failedKey.current = undefined;
      } catch (e) {
        failure = toApiError(e);
        failedKey.current = job.key;
      }
      if (isLatest()) latestKey.current = undefined;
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
    (v: T, opts?: { skipIfFailed?: boolean }) => {
      const k = keyRef.current?.(v);
      if (k !== undefined) {
        if (k === latestKey.current) return false;
        if (opts?.skipIfFailed && k === failedKey.current) return false;
      }
      latestKey.current = k;
      pending.current = { v, gen: ++gen.current, key: k };
      clearTimeout(timer.current);
      setStatus("saving");
      if (!inFlight.current) void drain();
      return true;
    },
    [drain],
  );

  const supersede = useCallback(() => {
    const g = ++gen.current;
    latestKey.current = undefined;
    return () => g === gen.current;
  }, []);

  return { submit, supersede, status, error };
}
