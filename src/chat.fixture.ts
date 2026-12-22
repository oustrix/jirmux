import type { ChatItem, ChatSnapshot, ChatUpdate, Issue } from "./api";

export const issue: Issue = {
  key: "A-1",
  summary: "Do the thing",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Task",
  priority: null,
  updated: "",
  sprints: [],
};

export const user = (id: string, text: string): ChatItem => ({
  kind: "user",
  id,
  text,
});

export const action = (
  id: string,
  over: Partial<Extract<ChatItem, { kind: "action" }>> = {},
): ChatItem => ({
  kind: "action",
  id,
  tool: "Bash",
  detail: "ls",
  status: "done",
  file: null,
  added: 0,
  removed: 0,
  ...over,
});

export const snapshot = (over: Partial<ChatSnapshot> = {}): ChatSnapshot => ({
  id: "c1",
  seq: 1,
  meta: {
    state: "finished",
    mode: "auto",
    pending_mode: null,
    error: null,
    queue: [],
  },
  items: [],
  from: 0,
  writable: true,
  ...over,
});

export const update = (
  seq: number,
  /** With their places in the feed. */
  items: [number, ChatItem][],
  meta: Partial<ChatUpdate["meta"]> = {},
): ChatUpdate => ({
  id: "c1",
  seq,
  meta: {
    state: "working",
    mode: "auto",
    pending_mode: null,
    error: null,
    queue: [],
    ...meta,
  },
  items: items.map(([at, item]) => ({ at, item })),
});
