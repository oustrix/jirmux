import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ChatItem,
  ChatMeta,
  ChatUpdate,
  ClaudeInfo,
  Elsewhere,
} from "../api";
import { action, issue, snapshot, update, user } from "../chat.fixture";
import { DiffLink } from "../diffLink";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getChat: vi.fn(),
  sendChatMessage: vi.fn(),
  sendHeldMessages: vi.fn(),
  unqueueChatMessage: vi.fn(),
  answerChatRequest: vi.fn(),
  setChatMode: vi.fn(),
  setChatModel: vi.fn(),
  getClaudeInfo: vi.fn(),
  onClaudeInfoChanged: vi.fn(),
  refreshClaudeInfo: vi.fn(),
  stopChat: vi.fn(),
  dismissChatError: vi.fn(),
  chatActionOutput: vi.fn(),
  openChatInRex: vi.fn(),
  onChatUpdate: vi.fn(),
  onSessionsChanged: vi.fn(),
  openUrl: vi.fn(),
  watchChat: vi.fn(),
}));
vi.mock("../api", () => api);

import ChatView from "./ChatView";

let emit: (u: ChatUpdate) => void;
let sessionsChanged: () => void;
let infoChanged: () => void;

const model = (value: string, name: string, over = {}) => ({
  value,
  id: `claude-${value}-1`,
  name,
  description: `About ${name}`,
  efforts: ["low", "medium", "max"],
  more: false,
  ...over,
});
const command = (name: string, over = {}) => ({
  name,
  description: `About ${name}`,
  hint: "",
  aliases: [],
  ...over,
});
const info: ClaudeInfo = {
  commands: [
    command("compact", { hint: "<instructions>" }),
    command("code-review", { aliases: ["review"] }),
    command("revmux:revmux", { aliases: ["revmux"] }),
  ],
  models: [
    model("opus", "Opus 5.6"),
    model("haiku", "Haiku 5.5", { efforts: [] }),
    model("old", "Opus 4", { more: true }),
  ],
  model: "claude-opus-1",
  effort: "medium",
  limits: {
    five_hour: { percent: 26, resets_at: 1 },
    seven_day: { percent: 81, resets_at: null },
  },
};

beforeEach(() => {
  for (const f of Object.values(api))
    f.mockReset().mockResolvedValue(undefined);
  forgetKept();
  api.getChat.mockResolvedValue(snapshot());
  api.onChatUpdate.mockImplementation(async (cb) => {
    emit = cb;
    return () => {};
  });
  api.getClaudeInfo.mockResolvedValue(info);
  api.onClaudeInfoChanged.mockImplementation(async (cb) => {
    infoChanged = cb;
    return () => {};
  });
  api.onSessionsChanged.mockImplementation(async (cb) => {
    sessionsChanged = cb;
    return () => {};
  });
});
afterEach(cleanup);

const show = (elsewhere?: Elsewhere) =>
  render(
    <ChatView id="c1" issue={issue} title="Fix it" elsewhere={elsewhere} />,
  );

const open = async (items: ChatItem[], over = {}) => {
  api.getChat.mockResolvedValue(snapshot({ items, ...over }));
  const r = show();
  await screen.findByRole("textbox", { name: "Message" });
  return r;
};

const box = () =>
  screen.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
const button = (name: string | RegExp) =>
  screen.getByRole("button", { name }) as HTMLButtonElement;
const type = (text: string) =>
  fireEvent.change(box(), { target: { value: text } });
const meta = (over = {}) => ({ ...snapshot().meta, ...over });

describe("updates", () => {
  it("keeps one that comes between subscribing and loading", async () => {
    let answer: (s: unknown) => void = () => {};
    api.getChat.mockReturnValue(
      new Promise((r) => {
        answer = r;
      }),
    );
    show();
    await waitFor(() => expect(api.getChat).toHaveBeenCalled());
    act(() => emit(update(1, [[0, user("old", "in the snapshot already")]])));
    act(() => emit(update(2, [[1, user("u2", "second")]])));
    await act(async () => answer(snapshot({ items: [user("u1", "first")] })));
    expect(screen.getByText("first")).toBeTruthy();
    expect(screen.getAllByText("second")).toHaveLength(1);
    expect(screen.queryByText("in the snapshot already")).toBeNull();
    expect(api.getChat).toHaveBeenCalledTimes(1);
  });

  it("replaces items by id and ignores other chats", async () => {
    await open([action("t1", { status: "running" })]);
    act(() => emit({ ...update(2, [[0, user("x", "foreign")]]), id: "c2" }));
    act(() => emit(update(2, [[0, action("t1", { detail: "ls -la" })]])));
    fireEvent.click(screen.getByText("1 action"));
    expect(screen.getByText("ls -la")).toBeTruthy();
    expect(screen.queryByText("foreign")).toBeNull();
  });

  it("reloads after a gap", async () => {
    await open([]);
    api.getChat.mockResolvedValue(
      snapshot({ seq: 5, items: [user("u", "caught up")] }),
    );
    act(() => emit(update(4, [])));
    expect(await screen.findByText("caught up")).toBeTruthy();
  });

  it("a failed chat follows its transcript too", async () => {
    await open([], { meta: meta({ state: "failed" }) });
    act(() => sessionsChanged());
    await waitFor(() => expect(api.getChat).toHaveBeenCalledTimes(2));
  });

  it("follows the transcript only while nothing runs", async () => {
    await open([], { meta: meta({ state: "not_running" }) });
    act(() => sessionsChanged());
    await waitFor(() => expect(api.getChat).toHaveBeenCalledTimes(2));
    act(() => emit(update(2, [])));
    act(() => sessionsChanged());
    expect(api.getChat).toHaveBeenCalledTimes(2);
  });

  it("loads earlier items on demand", async () => {
    await open([user("u", "late")], { from: 7 });
    fireEvent.click(button("Show earlier"));
    await waitFor(() =>
      expect(api.getChat).toHaveBeenLastCalledWith("c1", 400),
    );
    // Item 3 is not loaded; item 8 is new.
    act(() =>
      emit(
        update(2, [
          [3, user("x", "too early")],
          [8, user("y", "newest")],
        ]),
      ),
    );
    expect(screen.queryByText("too early")).toBeNull();
    expect(screen.getByText("newest")).toBeTruthy();
  });
});

describe("feed", () => {
  it("shows markup in a user message as text", async () => {
    await open([user("u", "<b>x</b>\n<script>1</script>")]);
    expect(document.querySelector(".chat-user")?.textContent).toBe(
      "<b>x</b>\n<script>1</script>",
    );
    expect(document.querySelector(".chat-user b")).toBeNull();
  });

  it("groups actions with totals and loads an output on click", async () => {
    api.chatActionOutput.mockResolvedValue({ text: "<i>out</i>", diff: null });
    await open([
      user("u", "go"),
      action("t1", { tool: "Edit", detail: "a.go", file: "a.go", added: 3 }),
      action("t2", {
        tool: "Edit",
        detail: "a.go",
        file: "a.go",
        added: 1,
        removed: 2,
      }),
      action("t3", { status: "failed" }),
      action("t5", { status: "denied" }),
      { kind: "text", id: "m", html: "<p>Done</p>" },
      action("t4"),
    ]);
    const groups = [...document.querySelectorAll(".chat-group > summary")];
    expect(groups.map((g) => g.textContent)).toEqual([
      "4 actions · 1 file edited +4 −2",
      "1 action",
    ]);
    fireEvent.click(groups[0]);
    expect(screen.getAllByText("Edited")).toHaveLength(2);
    expect(screen.getByText("failed")).toBeTruthy();
    // An interrupted action and a denied one look the same in the transcript.
    expect(screen.getByText("stopped")).toBeTruthy();
    expect(api.chatActionOutput).not.toHaveBeenCalled();
    fireEvent.click(screen.getAllByText("Edited")[0]);
    expect(await screen.findByText("<i>out</i>")).toBeTruthy();
    expect(api.chatActionOutput).toHaveBeenCalledWith("c1", "t1");
  });

  it("links an edited file to the diff without unfolding it", async () => {
    const openDiff = vi.fn();
    const link = vi.fn((file: string) => (file === "a.go" ? openDiff : null));
    const edit = { tool: "Edit", file: "a.go", added: 1 };
    const items = [
      action("t1", edit),
      action("t2", { ...edit, file: "/elsewhere.go" }),
      action("t3", { ...edit, status: "failed" }),
    ];
    api.getChat.mockResolvedValue(snapshot({ items }));
    render(
      <DiffLink value={link}>
        <ChatView id="c1" issue={issue} title="Fix it" elsewhere={undefined} />
      </DiffLink>,
    );
    fireEvent.click(await screen.findByText(/3 actions/));
    fireEvent.click(button("Open in Diff"));
    expect(openDiff).toHaveBeenCalledOnce();
    expect(document.querySelector(".chat-action[open]")).toBeNull();
  });

  it("shows an edit's diff with line numbers", async () => {
    api.chatActionOutput.mockResolvedValue({
      text: "ok",
      diff: {
        hunks: [
          { old_start: 7, new_start: 7, lines: [" a", "-b", "+B", "+C"] },
          { old_start: null, new_start: null, lines: ["-x"] },
        ],
        cut: true,
      },
    });
    await open([
      action("t1", { tool: "Edit", detail: "a.go", file: "a.go", added: 2 }),
    ]);
    fireEvent.click(screen.getByText("1 action · 1 file edited"));
    fireEvent.click(screen.getByText("Edited"));
    await screen.findByText("… diff cut");
    const rows = [...document.querySelectorAll(".diff-line")].map((r) =>
      [...r.children].map((c) => c.textContent),
    );
    expect(rows).toEqual([
      ["7", "7", " ", "a"],
      ["8", "", "-", "b"],
      ["", "8", "+", "B"],
      ["", "9", "+", "C"],
      ["", "", "-", "x"],
    ]);
    expect(screen.queryByText("ok")).toBeNull();
  });

  it("names what is going on", async () => {
    await open([user("u", "go")], { meta: meta({ state: "working" }) });
    expect(screen.getByText("Thinking…")).toBeTruthy();
    act(() =>
      emit(
        update(2, [[1, action("t", { detail: "go test", status: "running" })]]),
      ),
    );
    expect(document.querySelector(".chat-group > summary")?.textContent).toBe(
      "Running go test",
    );
    expect(screen.queryByText("Thinking…")).toBeNull();
    act(() => emit(update(3, [], { state: "not_running" })));
    expect(document.querySelector(".chat-group > summary")?.textContent).toBe(
      "1 action",
    );
  });

  it("offers the way down when scrolled up, naming a request", async () => {
    await open([user("u", "x")]);
    const feed = document.querySelector(".chat-feed") as HTMLElement;
    Object.defineProperties(feed, {
      scrollHeight: { value: 1000, configurable: true },
      clientHeight: { value: 200, configurable: true },
    });
    feed.scrollTop = 100;
    fireEvent.scroll(feed);
    expect(button("↓")).toBeTruthy();
    act(() => emit(update(2, [[1, permission]], { state: "needs_you" })));
    expect(feed.scrollTop).toBe(100);
    fireEvent.click(button("↓ Claude needs you"));
    expect(feed.scrollTop).toBe(1000);
    fireEvent.scroll(feed);
    expect(screen.queryByRole("button", { name: /↓/ })).toBeNull();
  });
});

const permission: ChatItem = {
  kind: "request",
  id: "perm:t",
  open: true,
  answer: null,
  request: {
    kind: "permission",
    tool: "Bash",
    detail: "make generate",
    description: "Mocks",
    rules: [],
  },
};

const plan: ChatItem = {
  kind: "request",
  id: "p",
  open: true,
  answer: null,
  request: { kind: "plan", html: "<h1>The plan</h1>" },
};

const questions: ChatItem = {
  kind: "request",
  id: "q",
  open: true,
  answer: null,
  request: {
    kind: "questions",
    questions: [
      {
        question: "Which one?",
        header: "One",
        multi: false,
        options: [
          { label: "A", description: "first" },
          { label: "B", description: "" },
        ],
      },
      {
        question: "Which tests?",
        header: "Tests",
        multi: true,
        options: [
          { label: "Unit", description: "" },
          { label: "E2E", description: "" },
        ],
      },
    ],
  },
};

const needs = { meta: meta({ state: "needs_you" }) };

describe("requests", () => {
  it("permission: allow, then one line is left", async () => {
    await open([permission], needs);
    expect(screen.getByText("Mocks")).toBeTruthy();
    fireEvent.click(button("Allow"));
    fireEvent.click(button("Allow"));
    expect(api.answerChatRequest).toHaveBeenCalledTimes(1);
    expect(api.answerChatRequest).toHaveBeenCalledWith("c1", "perm:t", {
      kind: "allow",
    });
    act(() =>
      emit(
        update(2, [
          [0, { ...permission, open: false, answer: "Allowed" } as ChatItem],
        ]),
      ),
    );
    expect(screen.getByText("Allowed: make generate")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
  });

  it("allow in this chat: only with suggested rules, which it shows", async () => {
    const withRules = {
      ...permission,
      id: "perm:r",
      request: {
        ...permission.request,
        rules: ["Bash(make generate)", "Read(//tmp/**)"],
      },
    } as ChatItem;
    await open([permission], needs);
    expect(
      screen.queryByRole("button", { name: "Allow in this chat" }),
    ).toBeNull();
    act(() => emit(update(2, [[0, withRules]])));
    expect(screen.getByText("Bash(make generate)")).toBeTruthy();
    expect(screen.getByText("Read(//tmp/**)")).toBeTruthy();
    fireEvent.click(button("Allow in this chat"));
    expect(api.answerChatRequest).toHaveBeenCalledWith("c1", "perm:r", {
      kind: "allow_in_chat",
    });
  });

  it("does not repeat a description that says the same", async () => {
    const same = {
      ...permission,
      request: { ...permission.request, description: "make generate" },
    } as ChatItem;
    await open([same], needs);
    expect(screen.getAllByText("make generate")).toHaveLength(1);
  });

  it("deny, and a failed answer can be repeated", async () => {
    api.answerChatRequest.mockRejectedValue({ code: "gone", message: "late" });
    await open([permission], needs);
    fireEvent.click(button("Deny"));
    expect((await screen.findByRole("alert")).textContent).toContain("late");
    await waitFor(() => expect(button("Deny").disabled).toBe(false));
    expect(api.answerChatRequest).toHaveBeenCalledWith("c1", "perm:t", {
      kind: "deny",
    });
  });

  it("questions: one, several and a custom answer", async () => {
    await open([questions], needs);
    const send = () => button("Send answers");
    expect(send().disabled).toBe(true);
    fireEvent.click(screen.getByRole("radio", { name: /^A/ }));
    expect(send().disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: "Unit" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "E2E" }));
    fireEvent.click(screen.getByRole("radio", { name: "Other" }));
    // Other without a text is not an answer.
    expect(send().disabled).toBe(true);
    fireEvent.change(
      screen.getByRole("textbox", { name: "Your answer to: Which one?" }),
      { target: { value: " Neither " } },
    );
    fireEvent.click(send());
    expect(api.answerChatRequest).toHaveBeenCalledWith("c1", "q", {
      kind: "answers",
      answers: { "Which one?": "Neither", "Which tests?": "Unit, E2E" },
    });
  });

  it("plan: approve, or send back with a comment", async () => {
    await open([plan], needs);
    expect(screen.getByText("The plan")).toBeTruthy();
    expect(button("Send back").disabled).toBe(true);
    fireEvent.change(
      screen.getByRole("textbox", { name: "What to change in the plan" }),
      { target: { value: "smaller" } },
    );
    fireEvent.click(button("Send back"));
    expect(api.answerChatRequest).toHaveBeenLastCalledWith("c1", "p", {
      kind: "send_back",
      comment: "smaller",
    });
    await waitFor(() => expect(button("Approve").disabled).toBe(false));
    fireEvent.click(button("Approve"));
    expect(api.answerChatRequest).toHaveBeenLastCalledWith("c1", "p", {
      kind: "approve",
    });
  });

  it("an unanswered one from the history has no buttons", async () => {
    await open([{ ...permission, open: false } as ChatItem]);
    expect(screen.getByText("Not answered: make generate")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
  });
});

describe("composer", () => {
  const sendingFailsLater = () => {
    let fail: (e: unknown) => void = () => {};
    api.sendChatMessage.mockReturnValue(
      new Promise((_, r) => {
        fail = r;
      }),
    );
    return () => act(async () => fail({ code: "error", message: "no" }));
  };

  it("Enter sends once, Shift+Enter does not", async () => {
    let done: () => void = () => {};
    api.sendChatMessage.mockReturnValue(
      new Promise<void>((r) => {
        done = r;
      }),
    );
    await open([]);
    type("  ");
    expect(button("Send").disabled).toBe(true);
    type("hello");
    fireEvent.keyDown(box(), { key: "Enter", shiftKey: true });
    fireEvent.keyDown(box(), { key: "Enter", isComposing: true });
    expect(api.sendChatMessage).not.toHaveBeenCalled();
    fireEvent.keyDown(box(), { key: "Enter" });
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(api.sendChatMessage).toHaveBeenCalledTimes(1);
    expect(api.sendChatMessage).toHaveBeenCalledWith(
      "c1",
      issue,
      "hello",
      false,
    );
    await act(async () => done());
    expect(box().value).toBe("");
  });

  it("keeps the text when sending fails", async () => {
    api.sendChatMessage.mockRejectedValue({ code: "busy", message: "busy" });
    await open([]);
    type("hello");
    fireEvent.click(button("Send"));
    await screen.findByRole("alert");
    expect(box().value).toBe("hello");
  });

  it("a message that fails comes back in front of what was typed since", async () => {
    const fail = sendingFailsLater();
    await open([]);
    type("first");
    fireEvent.click(button("Send"));
    expect(box().value).toBe("");
    type("second");
    await fail();
    expect(box().value).toBe("first\n\nsecond");
  });

  it("a message sent before leaving the chat is not in the draft after it", async () => {
    const fail = sendingFailsLater();
    const { unmount } = await open([]);
    type("hello");
    fireEvent.click(button("Send"));
    unmount();
    show();
    await screen.findByRole("textbox", { name: "Message" });
    expect(box().value).toBe("");
    // It failed after all: the composer on screen gets it back.
    await fail();
    expect(box().value).toBe("hello");
  });

  it("while working: Send and Stop", async () => {
    await open([], { meta: meta({ state: "working" }) });
    type("next");
    expect(box().value).toBe("next");
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(api.sendChatMessage).toHaveBeenCalledWith(
      "c1",
      issue,
      "next",
      false,
    );
    fireEvent.click(button("Stop"));
    expect(api.stopChat).toHaveBeenCalledWith("c1");
    await waitFor(() => expect(box().value).toBe(""));
  });

  const waiting = (id: string, text: string, held = false) => ({
    id,
    text,
    held,
  });

  it("edits and removes waiting messages", async () => {
    const queue = [waiting("q1", "one"), waiting("q2", "two")];
    await open([], { meta: meta({ state: "working", queue }) });
    const row = (text: string) =>
      within(screen.getByText(text).closest("li") as HTMLElement);
    type("draft");
    fireEvent.click(row("one").getByRole("button", { name: "Edit" }));
    await waitFor(() => expect(box().value).toBe("one\n\ndraft"));
    expect(api.unqueueChatMessage).toHaveBeenLastCalledWith("c1", "q1");
    fireEvent.click(row("two").getByRole("button", { name: "Remove" }));
    await waitFor(() =>
      expect(api.unqueueChatMessage).toHaveBeenLastCalledWith("c1", "q2"),
    );
    expect(box().value).toBe("one\n\ndraft");
    act(() => emit(update(2, [], { queue: [] })));
    expect(screen.queryByText("one")).toBeNull();
  });

  it("a message Claude has read is not copied into the composer", async () => {
    api.unqueueChatMessage.mockRejectedValue({
      code: "taken",
      message: "Claude has already read this message",
    });
    const queue = [waiting("q1", "one")];
    await open([], { meta: meta({ state: "working", queue }) });
    fireEvent.click(button("Edit"));
    await screen.findByText("Claude has already read this message");
    expect(box().value).toBe("");
  });

  it("messages given back are sent only when told to", async () => {
    const queue = [waiting("q1", "one", true), waiting("q2", "two", true)];
    await open([], { meta: meta({ queue }) });
    expect(screen.getByRole("region", { name: "Not sent" })).toBeTruthy();
    expect(api.sendHeldMessages).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(button("Send all")));
    expect(api.sendHeldMessages).toHaveBeenCalledWith("c1", issue, false);
  });

  it("a draft and half-given answers survive leaving", async () => {
    const { unmount } = await open([questions], needs);
    type("draft");
    fireEvent.click(screen.getByRole("radio", { name: /^A/ }));
    unmount();
    show();
    await screen.findByRole("textbox", { name: "Message" });
    expect(box().value).toBe("draft");
    expect(
      (screen.getByRole("radio", { name: /^A/ }) as HTMLInputElement).checked,
    ).toBe(true);
  });

  it("changes the mode, saying when it waits", async () => {
    await open([]);
    const select = () =>
      screen.getByRole("combobox", { name: "Mode" }) as HTMLSelectElement;
    expect(select().value).toBe("auto");
    fireEvent.change(select(), { target: { value: "plan" } });
    expect(api.setChatMode).toHaveBeenCalledWith("c1", "plan");
    expect(screen.queryByText("after this turn")).toBeNull();
    act(() => emit(update(2, [], { pending_mode: "plan" })));
    expect(select().value).toBe("plan");
    expect(screen.getByText("after this turn")).toBeTruthy();
  });

  it("is off when the folder is gone", async () => {
    await open([user("u", "old")], { writable: false });
    expect(box().disabled).toBe(true);
    expect(
      screen.getByText("The chat's folder has been deleted."),
    ).toBeTruthy();
  });
});

describe("open elsewhere", () => {
  it("asks first, and asks again after it was closed there", async () => {
    const { rerender } = show("rex");
    await screen.findByText("This chat is open in Rex.");
    expect(box().disabled).toBe(true);
    fireEvent.click(button("Continue here anyway"));
    expect(box().disabled).toBe(false);
    type("hi");
    fireEvent.click(button("Send"));
    expect(api.sendChatMessage.mock.calls[0][3]).toBe(true);
    const again = (e?: Elsewhere) =>
      rerender(<ChatView id="c1" issue={issue} title="Fix it" elsewhere={e} />);
    again(undefined);
    again("other");
    expect(
      await screen.findByText("This chat is open elsewhere."),
    ).toBeTruthy();
  });

  it("consent does not outlive leaving the chat", async () => {
    const { unmount } = show("rex");
    await screen.findByText("This chat is open in Rex.");
    fireEvent.click(button("Continue here anyway"));
    unmount();
    show("rex");
    expect(await screen.findByText("This chat is open in Rex.")).toBeTruthy();
    expect(box().disabled).toBe(true);
  });

  it("the backend's own finding is shown like an error", async () => {
    api.sendChatMessage.mockRejectedValue({
      code: "open_elsewhere",
      message: "This chat is open in Rex",
    });
    await open([]);
    type("hi");
    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: /anyway/ }));
    fireEvent.click(button("Send"));
    await waitFor(() =>
      expect(api.sendChatMessage.mock.calls.at(-1)?.[3]).toBe(true),
    );
  });
});

describe("Open in Rex", () => {
  it("is off for an empty chat", async () => {
    await open([]);
    expect(button("Open in Rex").disabled).toBe(true);
  });

  it("asks before stopping a running chat", async () => {
    await open([user("u", "x")]);
    fireEvent.click(button("Open in Rex"));
    expect(api.openChatInRex).not.toHaveBeenCalled();
    fireEvent.click(button("Stop here and open in Rex"));
    expect(api.openChatInRex).toHaveBeenCalledWith("c1", issue, true);
  });

  it("a second click does not open a second terminal", async () => {
    let opened: () => void = () => {};
    api.openChatInRex.mockReturnValue(
      new Promise<void>((done) => {
        opened = done;
      }),
    );
    await open([user("u", "x")], { meta: meta({ state: "not_running" }) });
    fireEvent.click(button("Open in Rex"));
    expect(button("Open in Rex").disabled).toBe(true);
    // Open, but not seen by the poll yet.
    await act(async () => opened());
    expect(screen.getByText("This chat is open in Rex.")).toBeTruthy();
    fireEvent.click(button("Open in Rex"));
    expect(screen.getByText("This chat is already open in Rex.")).toBeTruthy();
    expect(api.openChatInRex).toHaveBeenCalledTimes(1);
  });

  it("opens a resting chat at once", async () => {
    await open([user("u", "x")], { meta: meta({ state: "not_running" }) });
    fireEvent.click(button("Open in Rex"));
    expect(api.openChatInRex).toHaveBeenCalledWith("c1", issue, false);
  });
});

describe("errors", () => {
  it.each([
    ["auth", "x", /not logged in.*Run claude in a terminal/],
    ["limit", "x", /Usage limit reached. It resets at \d\d:\d\d/],
    ["died", "out of memory", /Claude Code stopped: out of memory/],
    ["not_found", "claude not found in PATH", /claude not found in PATH/],
    ["error", "Odd", /^Odd/],
  ])("%s is explained and can be dismissed", async (code, message, text) => {
    const error = {
      code,
      message,
      resets_at: code === "limit" ? 1797871200 : null,
    };
    await open([], { meta: meta({ state: "failed", error }) });
    expect(screen.getByRole("alert").textContent).toMatch(text);
    fireEvent.click(button("Dismiss"));
    expect(api.dismissChatError).toHaveBeenCalledWith("c1");
  });

  it("a chat not found yet is shown once the sessions are read", async () => {
    api.getChat.mockRejectedValueOnce({
      code: "gone",
      message: "Chat not found",
    });
    show();
    await screen.findByRole("alert");
    api.getChat.mockResolvedValue(snapshot({ items: [user("u", "Hello")] }));
    act(() => sessionsChanged());
    expect(await screen.findByText("Hello")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("a chat that cannot be loaded says why", async () => {
    api.getChat.mockRejectedValue({ code: "gone", message: "Chat not found" });
    show();
    expect((await screen.findByRole("alert")).textContent).toContain(
      "Chat not found",
    );
  });
});

describe("model and status", () => {
  const openWith = async (over: Partial<ChatMeta> = {}) => {
    const r = await open([], { meta: meta(over) });
    await screen.findByText("26%");
    return r;
  };
  const button = () => screen.getByRole("button", { name: "Model and effort" });
  const click = (name: string | RegExp) =>
    fireEvent.click(screen.getByRole("button", { name }));

  it("shows the user's defaults in a new chat", async () => {
    await openWith();
    expect(button().textContent).toBe("Opus 5.6 · medium ▾");
    fireEvent.click(button());
    click(/^Haiku/);
    expect(api.setChatModel).toHaveBeenLastCalledWith("c1", { model: "haiku" });
    click("max");
    expect(api.setChatModel).toHaveBeenLastCalledWith("c1", { effort: "max" });
    // What is chosen already is not sent again.
    click(/^Opus 5.6/);
    click("medium");
    expect(api.setChatModel).toHaveBeenCalledTimes(2);
  });

  it("shows the chat's own model, by alias or id", async () => {
    await openWith({ model: { model: "claude-haiku-1", effort: "low" } });
    // It has no effort levels.
    expect(button().textContent).toBe("Haiku 5.5 ▾");
    act(() => emit(update(2, [], { model: { model: "opus", effort: "max" } })));
    expect(button().textContent).toBe("Opus 5.6 · max ▾");
    act(() =>
      emit(update(3, [], { model: { model: "claude-new-9", effort: null } })),
    );
    expect(button().textContent).toBe("new-9 · medium ▾");
  });

  it("says that the model changes after the turn", async () => {
    await openWith({ state: "working", model_pending: true });
    screen.getByText("after this turn");
  });

  it("keeps older models apart and closes", async () => {
    await openWith();
    fireEvent.click(button());
    expect(screen.queryByRole("button", { name: /^Opus 4/ })).toBeNull();
    click("More models");
    screen.getByRole("button", { name: /^Opus 4/ });
    // Taken before a listener of the page on the document, as in `ChatsTab`.
    const page = vi.fn((e: Event) => e.defaultPrevented);
    document.addEventListener("keydown", page, { once: true });
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(page).toHaveReturnedWith(true);
    expect(screen.queryByText("Effort")).toBeNull();
    expect(document.activeElement).toBe(button());
    fireEvent.click(button());
    fireEvent.pointerDown(document.body);
    expect(screen.queryByText("Effort")).toBeNull();
    fireEvent.click(button());
    screen.getByText("Effort");
    fireEvent.focusIn(box());
    expect(screen.queryByText("Effort")).toBeNull();
  });

  it("works without an answer from Claude Code", async () => {
    api.getClaudeInfo.mockRejectedValue({
      code: "error",
      message: "No claude",
    });
    const { container } = await open([]);
    expect(button().textContent).toBe("Model ▾");
    fireEvent.click(button());
    await screen.findByText("No claude");
    expect(container.querySelector(".chat-status")?.textContent).toBe(
      "Context —5h —7d —",
    );
  });

  it("shows the context and the limits", async () => {
    await openWith({ context: { tokens: 85_000, window: null } });
    screen.getByText("Context 85k");
    expect(screen.getByText("26%").className).toBe("ok");
    expect(screen.getByText("81%").className).toBe("bad");
    act(() =>
      emit(update(2, [], { context: { tokens: 540_000, window: 1_000_000 } })),
    );
    expect(screen.getByText("54%").className).toBe("warn");
    screen.getByText(/540k \/ 1.0M/);
    api.getClaudeInfo.mockResolvedValue({
      ...info,
      limits: {
        five_hour: { percent: 33, resets_at: null },
        seven_day: null,
      },
    });
    act(() => infoChanged());
    await screen.findByText("33%");
    screen.getByText("7d —");
  });
});

describe("slash commands", () => {
  // The mode's select has options too.
  const options = () =>
    [...document.querySelectorAll(".slash-list [role=option] span")].map(
      (o) => o.textContent,
    );
  const chosenOption = () =>
    within(screen.getByRole("listbox", { name: "Commands" })).getByRole(
      "option",
      { selected: true },
    );
  const chosen = () => chosenOption().querySelector("span")?.textContent;
  const key = (key: string, over = {}) =>
    fireEvent.keyDown(box(), { key, ...over });
  const openTyped = async (text: string) => {
    await open([]);
    await screen.findByText(/Opus 5\.6/);
    type(text);
  };

  it("lists them and puts the chosen one into the message", async () => {
    await openTyped("/");
    expect(options()).toEqual(["/compact", "/code-review", "/revmux:revmux"]);
    screen.getByText("<instructions>");
    screen.getByText("About compact");
    key("ArrowUp");
    expect(chosen()).toBe("/revmux:revmux");
    expect(box().getAttribute("aria-activedescendant")).toBe(chosenOption().id);
    key("ArrowDown");
    key("ArrowDown");
    expect(chosen()).toBe("/code-review");
    key("Enter");
    expect(box().value).toBe("/code-review ");
    expect(options()).toEqual([]);
    expect(api.sendChatMessage).not.toHaveBeenCalled();
    key("Enter");
    await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalledTimes(1));
    expect(api.sendChatMessage.mock.calls[0][2]).toBe("/code-review ");
  });

  it("picks with Tab and with a click", async () => {
    await openTyped("/revm");
    key("Tab", { shiftKey: true });
    expect(box().value).toBe("/revm");
    key("Tab");
    expect(box().value).toBe("/revmux:revmux ");
    type("/com");
    const option = chosenOption();
    // The message keeps the focus.
    expect(fireEvent.mouseDown(option)).toBe(false);
    fireEvent.click(option);
    expect(box().value).toBe("/compact ");
  });

  it("sends a command typed in full, and what is not a command", async () => {
    await openTyped("/review");
    for (const text of ["/review", "/Users/x", "/unknown"]) {
      type(text);
      key("Enter");
      await waitFor(() =>
        expect(api.sendChatMessage.mock.lastCall?.[2]).toBe(text),
      );
      await waitFor(() => expect(box().value).toBe(""));
    }
  });

  it("leaves Enter to an input method", async () => {
    await openTyped("/com");
    key("Enter", { isComposing: true });
    expect(box().value).toBe("/com");
  });

  it("closes on Escape and when the message is left", async () => {
    await openTyped("/co");
    expect(key("Escape")).toBe(false);
    expect(options()).toEqual([]);
    expect(box().value).toBe("/co");
    // With no list it is for the page.
    expect(key("Escape")).toBe(true);
    type("/com");
    expect(options()).toEqual(["/compact"]);
    fireEvent.blur(box());
    expect(options()).toEqual([]);
  });

  it("stays closed when a command could not be sent", async () => {
    await openTyped("/compact");
    api.sendChatMessage.mockRejectedValue({ code: "error", message: "No way" });
    key("Enter");
    await screen.findByText("No way");
    expect(box().value).toBe("/compact");
    expect(options()).toEqual([]);
  });

  it("asks for new ones when it opens again on an unfinished name", async () => {
    await openTyped("/co");
    fireEvent.blur(box());
    type("/com");
    expect(api.refreshClaudeInfo).toHaveBeenCalledTimes(2);
  });

  it("asks for new ones once per opening and keeps the choice", async () => {
    await openTyped("/");
    type("/c");
    type("/co");
    expect(api.refreshClaudeInfo).toHaveBeenCalledTimes(1);
    key("ArrowDown");
    expect(chosen()).toBe("/code-review");
    api.getClaudeInfo.mockResolvedValue({
      ...info,
      commands: [command("cook"), ...info.commands],
    });
    act(() => infoChanged());
    await screen.findByText("/cook");
    expect(chosen()).toBe("/code-review");
    type("");
    type("/");
    expect(api.refreshClaudeInfo).toHaveBeenCalledTimes(2);
  });

  it("sends without an answer from Claude Code", async () => {
    api.getClaudeInfo.mockRejectedValue({
      code: "error",
      message: "No claude",
    });
    api.refreshClaudeInfo.mockRejectedValue({ code: "error", message: "no" });
    await open([]);
    type("/com");
    expect(options()).toEqual([]);
    key("Enter");
    await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
  });
});
