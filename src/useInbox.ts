import { getInbox, type Inbox, onPipelineChanged } from "./api";
import { useChatsMoved } from "./useActiveChats";
import { useReloaded } from "./useReloaded";
import { useTauriEvent } from "./useTauriEvent";

const EMPTY: Inbox = { rows: [], working: 0, queued: 0 };

/** What waits for the user in all tasks. */
export function useInbox(): Inbox {
  const [inbox, load] = useReloaded(getInbox, EMPTY);
  useTauriEvent(onPipelineChanged, load);
  useChatsMoved(load);
  return inbox;
}
