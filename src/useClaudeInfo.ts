import { useEffect, useState } from "react";
import {
  type ClaudeInfo,
  getClaudeInfo,
  type Limits,
  onClaudeLimits,
} from "./api";
import { usePoll } from "./usePoll";
import { useTauriEvent } from "./useTauriEvent";

/** The backend asks Claude Code less often; this also moves the time left. */
const EVERY_MS = 60_000;

/** The models, the user's defaults and the account's limits. */
export function useClaudeInfo(): {
  info: ClaudeInfo | null;
  error: string | null;
} {
  const { data, error } = usePoll(getClaudeInfo, EVERY_MS);
  // Told by a turn after `data` was asked for.
  const [limits, setLimits] = useState<Limits | null>(null);
  useTauriEvent(onClaudeLimits, setLimits);
  // biome-ignore lint/correctness/useExhaustiveDependencies: newer data has them
  useEffect(() => setLimits(null), [data]);
  return {
    info: data && limits ? { ...data, limits } : data,
    error: error?.message ?? null,
  };
}
