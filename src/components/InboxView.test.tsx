import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveChat, Inbox, InboxRow, PipelineView, Run } from "../api";
import { active, inboxRow } from "../chat.fixture";
import {
  codeRun,
  decision,
  pipeRun,
  pipeView,
  solution,
  stepNow,
  stepRun,
} from "../pipeline.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  onPipelineChanged: vi.fn(),
  approveSolution: vi.fn(),
  sendBackSolution: vi.fn(),
  continuePipeline: vi.fn(),
  retryStep: vi.fn(),
  fileReady: vi.fn(),
  chatsElsewhere: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("../api", () => api);
vi.mock("./TopBar", () => ({ default: () => null }));
vi.mock("./ChatView", () => ({
  default: ({ id, title }: { id: string; title: string }) => (
    <div>
      chat {id} {title}
      <textarea aria-label="Message" />
      <button type="button">Send</button>
    </div>
  ),
}));

import { ChatSwitch } from "./ChatSwitcher";
import InboxView from "./InboxView";

const go = { onOpenTask: vi.fn(), onView: vi.fn() };
const page = (rows: InboxRow[], over: Partial<Inbox> = {}, shown = true) => (
  <InboxView
    inbox={{ rows, working: 0, queued: 0, ...over }}
    active={shown}
    title="Sprint"
    error={null}
    lastOk={null}
    updater={{} as never}
    {...go}
  />
);
const chatRow = (key: string, over: Partial<InboxRow> = {}) =>
  inboxRow(key, {
    kind: "chat",
    chat: `chat-${key}`,
    label: "a chat asks",
    step: null,
    ...over,
  });
const button = (name: string | RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const row = (key: string) => button(new RegExp(`^${key}`));
const current = () =>
  document.querySelector('[aria-current="true"]')?.textContent ?? "";
const settle = () => act(async () => {});
const pipelines: Record<string, PipelineView> = {};
/** The pipeline of the task, as the backend tells of it. */
const has = (key: string, run: Run, over = {}) => {
  const issue = { ...run.issue, key };
  pipelines[key] = pipeView({ ...run, issue }, over);
};

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.getPipeline.mockImplementation(async (key) => pipelines[key]);
  api.onPipelineChanged.mockResolvedValue(() => {});
  api.chatsElsewhere.mockResolvedValue({});
});
afterEach(async () => {
  cleanup();
  forgetKept();
  vi.resetAllMocks();
});

describe("the list", () => {
  it("says that nothing waits, and what goes on", () => {
    render(page([], { working: 3, queued: 2 }));
    expect(screen.getByText("Nothing needs you")).toBeTruthy();
    expect(screen.getByText("3 at work, 2 in the queue")).toBeTruthy();
  });

  it("tells the task, what it wants and since when", () => {
    const since = Date.now() / 1000 - 12 * 60 - 5;
    render(
      page([
        chatRow("A-1", { since, also: ["tests to look at", "new solution"] }),
      ]),
    );
    expect(row("A-1").textContent).toBe("A-112mDo the thinga chat asks");
    // The details name the rest.
    expect(
      screen.getByText("Also: tests to look at, new solution"),
    ).toBeTruthy();
  });

  it("moves with the arrows", async () => {
    render(page([chatRow("A-1"), chatRow("A-2")]));
    expect(current()).toContain("A-1");
    fireEvent.keyDown(document.body, { key: "ArrowDown" });
    expect(current()).toContain("A-2");
    expect(document.activeElement).toBe(row("A-2"));
    fireEvent.keyDown(row("A-2"), { key: "ArrowDown" });
    expect(current()).toContain("A-2");
    fireEvent.keyDown(row("A-2"), { key: "ArrowUp" });
    expect(current()).toContain("A-1");
    // In a text they move the caret.
    const field = screen.getByRole("textbox");
    field.focus();
    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(current()).toContain("A-1");
    await settle();
  });
});

describe("the details", () => {
  it("are the chat that has to be answered", async () => {
    const asks = { kind: "pipeline", label: "Implementer asks" } as const;
    render(page([chatRow("A-1", { ...asks, step: "code" })]));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    expect(api.getPipeline).not.toHaveBeenCalled();
    fireEvent.click(button("Open task"));
    expect(go.onOpenTask).toHaveBeenCalledWith(
      expect.objectContaining({ key: "A-1" }),
      "chats",
      "chat-A-1",
    );
    await settle();
  });

  it("are the step's panel, with its buttons", async () => {
    const decisions = [decision(1, { reversible: false })];
    const result = { kind: "solution" as const, ...solution(), decisions };
    has("A-1", pipeRun({ solution: { result } }));
    render(
      page([
        inboxRow("A-1", { step: "approval", label: "1 decision is yours" }),
      ]),
    );
    fireEvent.click(await screen.findByRole("button", { name: /^Decide/ }));
    expect(api.approveSolution).toHaveBeenCalledWith(
      "A-1",
      3,
      [],
      [{ decision: 1, option: 1 }],
    );
    await settle();
    fireEvent.click(button("Discuss in chat"));
    expect(go.onOpenTask).toHaveBeenLastCalledWith(
      expect.objectContaining({ key: "A-1" }),
      "chats",
      "arch",
    );
    fireEvent.click(button("Open task"));
    expect(go.onOpenTask).toHaveBeenLastCalledWith(
      expect.objectContaining({ key: "A-1" }),
      "pipeline",
      null,
    );
  });

  it("say what went wrong", async () => {
    has(
      "A-1",
      codeRun({ state: "needs_you", why: { kind: "failed", message: "Oh" } }),
    );
    api.retryStep.mockRejectedValue({ code: "error", message: "Not now" });
    render(page([inboxRow("A-1", { step: "code" })]));
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Not now");
  });

  it("continue a pipeline whose task left the board", async () => {
    has(
      "A-1",
      codeRun({ state: "waiting" }, { paused: true, left_board: true }),
      {
        now: {
          can_continue: true,
          steps: { code: stepNow({ waits_for: "continue" }) },
        },
      },
    );
    render(page([inboxRow("A-1", { step: "code" })]));
    fireEvent.click(await screen.findByRole("button", { name: "Continue" }));
    expect(api.continuePipeline).toHaveBeenCalledWith("A-1");
    await settle();
  });

  it("continue one that a limit had stopped before it left the board", async () => {
    has(
      "A-1",
      codeRun(
        { state: "interrupted", why: { kind: "limit", until: 5 } },
        { paused: true, left_board: true },
      ),
      { now: { can_continue: true } },
    );
    render(page([inboxRow("A-1", { step: "code" })]));
    fireEvent.click(await screen.findByRole("button", { name: "Continue" }));
    expect(api.continuePipeline).toHaveBeenCalledWith("A-1");
    await settle();
  });

  it("lead from what is ready to its tabs, and out of the Inbox", async () => {
    has("A-1", codeRun({ state: "done" }, {}, stepRun({ state: "done" })));
    render(page([inboxRow("A-1", { kind: "ready", step: "ready" })]));
    fireEvent.click(await screen.findByRole("button", { name: "Open Diff" }));
    fireEvent.click(button("Open Pull requests"));
    expect(go.onOpenTask.mock.calls.map((c) => c[1])).toEqual([
      "diff",
      "pulls",
    ]);
    fireEvent.click(button("Remove from Inbox"));
    expect(api.fileReady).toHaveBeenCalledWith("A-1");
    await settle();
  });

  it("are not there while another page is on screen", async () => {
    const rows = [chatRow("A-1")];
    const { rerender } = render(page(rows, {}, false));
    expect(screen.queryByText(/^chat/)).toBeNull();
    expect(row("A-1")).toBeTruthy();
    rerender(page(rows));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    rerender(page(rows, {}, false));
    expect(screen.queryByText(/^chat/)).toBeNull();
    await settle();
  });
});

describe("the row shown", () => {
  const [a, b, c] = ["A-1", "A-2", "A-3"].map((key) => chatRow(key));

  it("gives way to the next one, and the last to the one before", async () => {
    const { rerender } = render(page([a, b, c]));
    fireEvent.click(row("A-2"));
    rerender(page([a, c]));
    expect(current()).toContain("A-3");
    rerender(page([a]));
    expect(current()).toContain("A-1");
    rerender(page([]));
    expect(screen.queryByText(/^chat/)).toBeNull();
    rerender(page([b]));
    expect(current()).toContain("A-2");
    await settle();
  });

  it("stays when others come before it", async () => {
    const { rerender } = render(page([b]));
    rerender(page([a, b]));
    expect(current()).toContain("A-2");
    // Then the one in its place.
    rerender(page([a, c]));
    expect(current()).toContain("A-3");
    await settle();
  });

  it("follows what its task wants now", async () => {
    has("A-1", pipeRun());
    const { rerender } = render(page([a, b]));
    rerender(page([b, inboxRow("A-1", { step: "approval" })]));
    expect(await screen.findByText(/proposes a solution/)).toBeTruthy();
  });

  it("stays while the user types, and says that it is over", async () => {
    const { rerender } = render(page([a, b]));
    const field = screen.getByRole<HTMLTextAreaElement>("textbox");
    act(() => field.focus());
    fireEvent.change(field, { target: { value: "Half" } });
    expect(screen.queryByRole("status")).toBeNull();
    rerender(page([b]));
    expect(screen.getByRole("status").textContent).toBe(
      "This does not wait for you any more",
    );
    expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe("Half");
    // A button beside the text still works, though it takes the focus.
    const send = button("Send");
    fireEvent.pointerDown(send);
    act(() => field.blur());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 5));
    });
    expect(send.isConnected).toBe(true);
    act(() => field.focus());
    fireEvent.pointerUp(send);
    act(() => field.blur());
    await waitFor(() => expect(current()).toContain("A-2"));
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByText(/^chat chat-A-2/)).toBeTruthy();
  });

  it("stays when it is a failed chat, whose row goes with a look", async () => {
    const failed = chatRow("A-1", { label: "a chat failed", failed: true });
    const { rerender } = render(page([failed, b]));
    rerender(page([b]));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
    // Nor does it give way to what else its task has.
    rerender(page([b, inboxRow("A-1", { kind: "ready", step: "ready" })]));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    fireEvent.click(row("A-2"));
    expect(screen.getByText(/^chat chat-A-2/)).toBeTruthy();
    // Until the user leaves the page.
    rerender(page([failed, b]));
    fireEvent.click(row("A-1"));
    rerender(page([b]));
    rerender(page([b], {}, false));
    rerender(page([b]));
    expect(screen.getByText(/^chat chat-A-2/)).toBeTruthy();
    await settle();
  });

  it("gives way once a failed chat is at work again", async () => {
    const failed = chatRow("A-1", { label: "a chat failed", failed: true });
    const at = (rows: InboxRow[], chats: ActiveChat[]) => (
      <ChatSwitch.Provider
        value={{ chats, open: vi.fn(), pipelines: [], openPipeline: vi.fn() }}
      >
        {page(rows)}
      </ChatSwitch.Provider>
    );
    const { rerender } = render(at([failed, b], []));
    const field = screen.getByRole("textbox");
    act(() => field.focus());
    rerender(at([b], []));
    rerender(at([b], [active("chat-A-1")]));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    // It has ended before the user leaves the field.
    rerender(at([b], []));
    act(() => field.blur());
    await waitFor(() => expect(current()).toContain("A-2"));
  });

  it("is not over while its task still waits", async () => {
    const { rerender } = render(page([a, b]));
    act(() => screen.getByRole("textbox").focus());
    const also = ["a chat asks"];
    rerender(page([inboxRow("A-1", { step: "code", also }), b]));
    expect(screen.getByText(/^chat chat-A-1/)).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
    await settle();
  });

  it("changes at the user's click, whatever was typed", async () => {
    render(page([a, b]));
    act(() => screen.getByRole("textbox").focus());
    fireEvent.click(row("A-2"));
    expect(screen.getByText(/^chat chat-A-2/)).toBeTruthy();
    await settle();
  });
});
