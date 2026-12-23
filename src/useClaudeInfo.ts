import { type ClaudeInfo, getClaudeInfo, onClaudeInfoChanged } from "./api";
import { usePoll } from "./usePoll";
import { useTauriEvent } from "./useTauriEvent";
import { useVisible } from "./useVisible";

/** The backend asks Claude Code less often; this also moves the time left. */
const EVERY_MS = 60_000;

/** The models, the user's defaults, the commands and the account's limits;
 * asked for only while `active`. */
export function useClaudeInfo(active = true): {
  info: ClaudeInfo | null;
  error: string | null;
} {
  const visible = useVisible();
  const { data, error, refresh } = usePoll(getClaudeInfo, EVERY_MS, {
    active: visible && active,
  });
  useTauriEvent<void>(onClaudeInfoChanged, refresh);
  return { info: data, error: error?.message ?? null };
}
