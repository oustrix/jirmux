import type {
  ActiveChat,
  ChatItem,
  ChatMeta,
  ChatSnapshot,
  ChatUpdate,
  InboxRow,
  Issue,
  PipelineSummary,
} from "./api";

export const issue: Issue = {
  key: "A-1",
  summary: "Do the thing",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Task",
  kind: "other",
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

const meta = (over: Partial<ChatMeta> = {}): ChatMeta => ({
  state: "finished",
  asks: null,
  unseen: false,
  mode: "auto",
  read_only: false,
  pending_mode: null,
  model: { model: null, effort: null },
  model_pending: false,
  context: null,
  error: null,
  queue: [],
  ...over,
});

export const snapshot = (over: Partial<ChatSnapshot> = {}): ChatSnapshot => ({
  id: "c1",
  seq: 1,
  meta: meta(),
  items: [],
  from: 0,
  writable: true,
  ...over,
});

export const update = (
  seq: number,
  /** With their places in the feed. */
  items: [number, ChatItem][],
  over: Partial<ChatMeta> = {},
): ChatUpdate => ({
  id: "c1",
  seq,
  meta: meta({ state: "working", ...over }),
  items: items.map(([at, item]) => ({ at, item })),
});

export const active = (
  id: string,
  over: Partial<ActiveChat> = {},
): ActiveChat => ({
  id,
  title: `Title ${id}`,
  issue,
  state: "working",
  asks: null,
  agent: false,
  ...over,
});

export const pipeline = (
  key: string,
  over: Partial<PipelineSummary> = {},
): PipelineSummary => ({
  issue: { ...issue, key },
  step: "Code",
  state: "working",
  label: "factory: code",
  chat: null,
  since: null,
  agent: "Implementer",
  factory: false,
  can_hand_over: false,
  solution_version: 1,
  calls: true,
  asks: null,
  shown: true,
  decisions: null,
  research: false,
  other_kind: false,
  ...over,
});

export const inboxRow = (
  key: string,
  over: Partial<InboxRow> = {},
): InboxRow => ({
  issue: { ...issue, key },
  kind: "pipeline",
  label: "approve the solution",
  also: [],
  step: "approval",
  chat: null,
  failed: false,
  since: null,
  ...over,
});
