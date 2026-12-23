import type { Ask, ChatState } from "./api";

export const STATES: Record<ChatState, string> = {
  not_running: "Not running",
  working: "Working",
  needs_you: "Needs you",
  finished: "Finished",
  failed: "Failed",
};

/** "working", "needs you: permission". */
export const chatLabel = (state: ChatState, asks: Ask | null) =>
  STATES[state].toLowerCase() + (asks ? `: ${asks}` : "");

export const titleOf = (chat: { title: string | null }) =>
  chat.title ?? "New chat";

/** Claude works or waits for the user. */
export const atWork = (state: ChatState) =>
  state === "working" || state === "needs_you";

/** Where `useKept` keeps which chat of the task is open. */
export const openChatKey = (task: string) => `open/${task}`;
