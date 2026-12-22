import type { Ask, ChatState } from "./api";

const LABELS: Record<ChatState, string> = {
  not_running: "not running",
  working: "working",
  finished: "finished",
  failed: "failed",
  needs_you: "needs you",
};

/** "working", "needs you: permission". */
export const chatLabel = (state: ChatState, asks: Ask | null) =>
  asks ? `${LABELS[state]}: ${asks}` : LABELS[state];

/** Where `useKept` keeps which chat of the task is open. */
export const openChatKey = (task: string) => `open/${task}`;
