import { useRef } from "react";
import { type ActiveChat, activeChats, onChatUpdate } from "./api";
import { useReloaded } from "./useReloaded";
import { useSessionsChanged } from "./useSessionsChanged";
import { useTauriEvent } from "./useTauriEvent";

/** Calls `moved` when what a chat does or asks may have changed. */
export function useChatsMoved(moved: () => void): void {
  // Updates come many times a second; only these changes matter here.
  const known = useRef(new Map<string, string>());
  useTauriEvent(onChatUpdate, ({ id, meta }) => {
    const now = `${meta.state} ${meta.asks} ${meta.unseen}`;
    if (known.current.get(id) === now) return;
    known.current.set(id, now);
    moved();
  });
  // A chat gets its title some time after it starts.
  useSessionsChanged(moved);
}

/** Chats that work, wait for the user or have ended a turn unseen; the most
 * urgent first. */
export function useActiveChats(): ActiveChat[] {
  const [chats, load] = useReloaded<ActiveChat[]>(activeChats, []);
  useChatsMoved(load);
  return chats;
}
