import { useCallback, useEffect, useRef, useState } from "react";
import { type ApiError, toApiError } from "./errors";

export type SaveStatus = "idle" | "saving" | "saved" | "error";

const SAVED_MS = 1500;

export type SendContext = {
  /** False once a newer value was submitted or `supersede()` was called. */
  isLatest: () => boolean;
};

export type SerialQueue<T> = {
  /** Returns false when the value was skipped (see `createSerialQueue`). */
  submit: (v: T, opts?: { skipIfFailed?: boolean }) => boolean;
  /** Makes everything submitted so far outdated; returns `isLatest` for the caller's own request. */
  supersede: () => () => boolean;
  /** Forgets the last failed key: `skipIfFailed` no longer skips it. */
  forgetFailed: () => void;
};

/**
 * Runs `send` one request at a time. Values submitted while a request is in
 * flight collapse to the latest one, which is sent when the current finishes.
 * `onSettled` gets the last send's failure (or null) once nothing is left.
 *
 * With `key`, `submit` skips (and returns false for) a value whose key equals
 * the latest one while that is queued or in flight; with `skipIfFailed` it
 * also skips a value whose key is that of the last failed send.
 *
 * Not tied to a component: a queue kept outside one keeps its order and
 * state across remounts.
 */
export function createSerialQueue<T>(
  send: (v: T, ctx: SendContext) => Promise<void>,
  {
    key,
    onSettled,
  }: {
    key?: (v: T) => string | undefined;
    onSettled?: (failure: ApiError | null) => void;
  } = {},
): SerialQueue<T> {
  let inFlight = false;
  let pending: { v: T; gen: number; key?: string } | null = null;
  // Bumped by every accepted submit and by supersede().
  let gen = 0;
  // Key of the latest value while it is queued or in flight.
  let latestKey: string | undefined;
  let failedKey: string | undefined;

  const drain = async () => {
    inFlight = true;
    let failure: ApiError | null = null;
    while (pending) {
      const job = pending;
      pending = null;
      const isLatest = () => job.gen === gen;
      try {
        await send(job.v, { isLatest });
        failure = null;
        if (failedKey === job.key) failedKey = undefined;
      } catch (e) {
        failure = toApiError(e);
        failedKey = job.key;
      }
      if (isLatest()) latestKey = undefined;
    }
    inFlight = false;
    onSettled?.(failure);
  };

  return {
    submit(v, opts) {
      const k = key?.(v);
      if (k !== undefined) {
        if (k === latestKey) return false;
        if (opts?.skipIfFailed && k === failedKey) return false;
      }
      latestKey = k;
      pending = { v, gen: ++gen, key: k };
      if (!inFlight) void drain();
      return true;
    },
    supersede() {
      const g = ++gen;
      latestKey = undefined;
      return () => g === gen;
    },
    forgetFailed() {
      failedKey = undefined;
    },
  };
}

/**
 * `createSerialQueue` owned by a component, with a save status for display.
 * The queue lives as long as the component; a send already running when it
 * unmounts still finishes.
 */
export function useSerialSave<T>(
  send: (v: T, ctx: SendContext) => Promise<void>,
  { key }: { key?: (v: T) => string } = {},
): SerialQueue<T> & {
  status: SaveStatus;
  error: ApiError | null;
} {
  const [status, setStatus] = useState<SaveStatus>("idle");
  const [error, setError] = useState<ApiError | null>(null);
  const sendRef = useRef(send);
  sendRef.current = send;
  const keyRef = useRef(key);
  keyRef.current = key;
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearTimeout(timer.current);
    };
  }, []);

  const [queue] = useState(() =>
    createSerialQueue<T>((v, ctx) => sendRef.current(v, ctx), {
      key: (v) => keyRef.current?.(v),
      onSettled: (failure) => {
        if (!mounted.current) return;
        setError(failure);
        if (failure) {
          setStatus("error");
          return;
        }
        setStatus("saved");
        timer.current = setTimeout(() => setStatus("idle"), SAVED_MS);
      },
    }),
  );

  const submit = useCallback(
    (v: T, opts?: { skipIfFailed?: boolean }) => {
      if (!queue.submit(v, opts)) return false;
      clearTimeout(timer.current);
      setStatus("saving");
      return true;
    },
    [queue],
  );

  return {
    submit,
    supersede: queue.supersede,
    forgetFailed: queue.forgetFailed,
    status,
    error,
  };
}
