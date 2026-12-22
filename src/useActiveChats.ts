import { useCallback, useEffect, useRef, useState } from "react";
import { type ActiveChat, activeChats, onChatUpdate } from "./api";
import { useSessionsChanged } from "./useSessionsChanged";
import { useTauriEvent } from "./useTauriEvent";

/** Chats that work, wait for the user or have ended a turn unseen; the most
 * urgent first. */
export function useActiveChats(): ActiveChat[] {
  const [chats, setChats] = useState<ActiveChat[]>([]);
  const reqId = useRef(0);
  const load = useCallback(() => {
    const id = ++reqId.current;
    activeChats()
      .then((c) => {
        if (id !== reqId.current) return;
        // Most reloads bring nothing new: do not render the app for them.
        setChats((old) =>
          JSON.stringify(old) === JSON.stringify(c) ? old : c,
        );
      })
      .catch(() => {});
  }, []);
  useEffect(load, [load]);
  // Updates come many times a second; only these changes matter here.
  const known = useRef(new Map<string, string>());
  useTauriEvent(onChatUpdate, ({ id, meta }) => {
    const now = `${meta.state} ${meta.asks} ${meta.unseen}`;
    if (known.current.get(id) === now) return;
    known.current.set(id, now);
    load();
  });
  // A chat gets its title some time after it starts.
  useSessionsChanged(load);
  return chats;
}
