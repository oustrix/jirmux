import { useCallback, useEffect, useRef, useState } from "react";
import {
  type ChatItem,
  type ChatSnapshot,
  type ChatUpdate,
  getChat,
  onChatUpdate,
} from "./api";
import { toApiError } from "./errors";
import { useSessionsChanged } from "./useSessionsChanged";

const PAGE = 200;

/** Items missing from a cut snapshot: an update to one of them is dropped. */
const isLate = (i: ChatItem) =>
  (i.kind === "action" && i.status !== "running") ||
  (i.kind === "request" && !i.open);

function merge(s: ChatSnapshot, u: ChatUpdate): ChatSnapshot {
  if (u.items.length === 0) return { ...s, seq: u.seq, meta: u.meta };
  const items = [...s.items];
  for (const item of u.items) {
    // Changes are near the end.
    const at = items.findLastIndex((i) => i.id === item.id);
    if (at >= 0) items[at] = item;
    else if (!s.earlier || !isLate(item)) items.push(item);
  }
  return { ...s, seq: u.seq, meta: u.meta, items };
}

/**
 * A chat kept up to date: a snapshot, then numbered updates. Updates are
 * listened to before the snapshot is asked for, so none is lost; a missing
 * number means asking for a new snapshot.
 */
export function useChat(id: string): {
  chat: ChatSnapshot | null;
  error: string | null;
  reload: () => void;
  showEarlier: () => void;
} {
  const [chat, setChatState] = useState<ChatSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const current = useRef<ChatSnapshot | null>(null);
  // Updates that came while a snapshot was on its way.
  const waiting = useRef<ChatUpdate[] | null>([]);
  const limit = useRef(PAGE);
  const reqId = useRef(0);

  const load = useCallback(() => {
    const req = ++reqId.current;
    waiting.current ??= [];
    getChat(id, limit.current)
      .then((s) => {
        if (req !== reqId.current) return;
        let next = s;
        for (const u of waiting.current ?? [])
          if (u.seq === next.seq + 1) next = merge(next, u);
        const last = waiting.current?.at(-1);
        waiting.current = null;
        current.current = next;
        setChatState(next);
        setError(null);
        if (last && last.seq > next.seq) load();
      })
      .catch((e) => {
        if (req === reqId.current) setError(toApiError(e).message);
      });
  }, [id]);

  const apply = useCallback(
    (u: ChatUpdate) => {
      if (u.id !== id) return;
      if (waiting.current) {
        waiting.current.push(u);
        return;
      }
      const s = current.current;
      if (!s || u.seq <= s.seq) return;
      if (u.seq > s.seq + 1) {
        load();
        return;
      }
      current.current = merge(s, u);
      setChatState(current.current);
    },
    [id, load],
  );

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    onChatUpdate(apply)
      .then((u) => {
        if (gone) u();
        else unlisten = u;
      })
      .catch(() => {})
      .finally(() => !gone && load());
    return () => {
      gone = true;
      reqId.current++;
      unlisten?.();
    };
  }, [apply, load]);

  // Without a process the chat may go on in a terminal.
  useSessionsChanged(() => {
    if (current.current?.meta.state === "not_running") load();
  });

  const showEarlier = useCallback(() => {
    limit.current += PAGE;
    load();
  }, [load]);

  return { chat, error, reload: load, showEarlier };
}
