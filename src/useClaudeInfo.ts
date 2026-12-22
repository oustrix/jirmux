import { type ClaudeInfo, getClaudeInfo, onClaudeInfoChanged } from "./api";
import { usePoll } from "./usePoll";
import { useTauriEvent } from "./useTauriEvent";
import { useVisible } from "./useVisible";

/** The backend asks Claude Code less often; this also moves the time left. */
const EVERY_MS = 60_000;

/** The models, the user's defaults, the commands and the account's limits. */
export function useClaudeInfo(): {
  info: ClaudeInfo | null;
  error: string | null;
} {
  const { data, error, refresh } = usePoll(getClaudeInfo, EVERY_MS, {
    active: useVisible(),
  });
  useTauriEvent<void>(onClaudeInfoChanged, refresh);
  return { info: data, error: error?.message ?? null };
}
