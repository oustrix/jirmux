import type { Ask, ChatState } from "./api";

export const STATES: Record<ChatState, string> = {
  not_running: "Not running",
  working: "Working",
  needs_you: "Needs you",
  finished: "Finished",
  failed: "Failed",
};

/** The order of lists: what calls the user first. */
export const URGENCY: Record<ChatState, number> = {
  needs_you: 0,
  failed: 1,
  finished: 2,
  working: 3,
  not_running: 4,
};

/** "working", "needs you: permission". */
export const chatLabel = (state: ChatState, asks: Ask | null) =>
  STATES[state].toLowerCase() + (asks ? `: ${asks}` : "");

export const titleOf = (chat: { title: string | null }) =>
  chat.title ?? "New chat";

/** Claude works or waits for the user. */
export const atWork = (state: ChatState) =>
  state === "working" || state === "needs_you";

/** Where `useKept` keeps what is typed in a chat and not sent. */
export const draftKey = (chat: string) => `draft/${chat}`;

/** Where `useKept` keeps which chat of the task is open. */
export const openChatKey = (task: string) => `open/${task}`;
