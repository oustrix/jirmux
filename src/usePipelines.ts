import { useCallback, useEffect, useMemo, useRef } from "react";
import {
  getPipeline,
  onPipelineChanged,
  type PipelineSummary,
  type PipelineView,
  pipelines,
} from "./api";
import type { ApiError } from "./errors";
import { usePoll } from "./usePoll";
import { useReloaded } from "./useReloaded";
import { useTauriEvent } from "./useTauriEvent";
import { useVisible } from "./useVisible";

/** No event tells about the worktrees on a card: the user may commit there. */
const POLL_MS = 5_000;

/**
 * The pipeline of a task. Being asked for it marks a ready one as looked at, so
 * this is only for what the user sees: nothing is asked while the window is
 * hidden or after the unmount. The key must not change while mounted.
 */
export function usePipeline(key: string): {
  view: PipelineView | null;
  /** When it was read: another object with every answer. */
  readAt: Date | null;
  error: ApiError | null;
  reload: () => void;
} {
  const visible = useVisible();
  const { data, lastOk, error, refresh } = usePoll(
    useCallback(() => getPipeline(key), [key]),
    POLL_MS,
    { active: visible },
  );
  const seen = useRef(visible);
  useEffect(() => {
    seen.current = visible;
    return () => {
      seen.current = false;
    };
  }, [visible]);
  const reload = useCallback(() => {
    if (seen.current) refresh();
  }, [refresh]);
  useTauriEvent(onPipelineChanged, (changed) => {
    if (changed === key) reload();
  });
  return { view: data, readAt: lastOk, error, reload };
}

/** The pipelines of all tasks, the most urgent first. */
export function usePipelineSummaries(): PipelineSummary[] {
  const [all, load] = useReloaded<PipelineSummary[]>(pipelines, []);
  useTauriEvent(onPipelineChanged, load);
  return useMemo(() => all.filter((p) => p.shown), [all]);
}
