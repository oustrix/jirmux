import { useCallback, useEffect, useRef, useState } from "react";
import {
  type ChatState,
  type LiveTask,
  liveChatTasks,
  onChatUpdate,
} from "./api";
import { useTauriEvent } from "./useTauriEvent";

/** Tasks with a chat that works or waits for the user. */
export function useLiveTasks(): LiveTask[] {
  const [tasks, setTasks] = useState<LiveTask[]>([]);
  const reqId = useRef(0);
  const load = useCallback(() => {
    const id = ++reqId.current;
    liveChatTasks()
      .then((t) => id === reqId.current && setTasks(t))
      .catch(() => {});
  }, []);
  useEffect(load, [load]);
  // Updates come many times a second; only a changed state matters here.
  const states = useRef(new Map<string, ChatState>());
  useTauriEvent(onChatUpdate, (u) => {
    if (states.current.get(u.id) === u.meta.state) return;
    states.current.set(u.id, u.meta.state);
    load();
  });
  return tasks;
}
