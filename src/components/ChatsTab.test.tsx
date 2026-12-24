import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useContext } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatSummary, ChatUpdate, WorktreePlan } from "../api";
import { issue, update } from "../chat.fixture";
import { DiffLink } from "../diffLink";
import { forgetKept, keep } from "../useKept";

const api = vi.hoisted(() => ({
  listChats: vi.fn(),
  listTaskRepos: vi.fn(),
  chatsElsewhere: vi.fn(),
  newChat: vi.fn(),
  deleteChat: vi.fn(),
  listRepos: vi.fn(),
  planWorktree: vi.fn(),
  createWorktree: vi.fn(),
  onSessionsChanged: vi.fn(),
  onChatUpdate: vi.fn(),
  getAnalysisState: vi.fn(),
  onAnalysisProgress: vi.fn(),
}));
vi.mock("../api", () => api);
const dialog = vi.hoisted(() => ({
  showChatMenu: vi.fn(),
  confirmDeleteChat: vi.fn(),
}));
vi.mock("../dialog", () => dialog);
function FileLink({ file }: { file: string }) {
  const open = useContext(DiffLink)(file);
  return (
    open && (
      <button type="button" onClick={open}>
        diff {file}
      </button>
    )
  );
}
vi.mock("./ChatView", () => ({
  default: ({ id, elsewhere }: { id: string; elsewhere?: string }) => (
    <div>
      chat {id} {elsewhere}
      <FileLink file="etcd-test/a/b.go" />
      <FileLink file="notes.md" />
      <textarea aria-label="Message" />
    </div>
  ),
}));

import ChatsTab from "./ChatsTab";

const chat = (id: string, over: Partial<ChatSummary> = {}): ChatSummary => ({
  id,
  title: `Title ${id}`,
  last_activity: new Date().toISOString(),
  user_messages: 2,
  state: "not_running",
  ...over,
});
const planned: WorktreePlan = {
  kind: "AddExistingBranch",
  path: "/wt/A-1/repo",
  branch: "A-1",
};
const onOpenDiff = vi.fn();
let emit: (u: ChatUpdate) => void;
let sessionsChanged: () => void;

beforeEach(() => {
  for (const f of Object.values(api))
    f.mockReset().mockResolvedValue(undefined);
  // The menu's only item is picked at once.
  dialog.showChatMenu.mockReset().mockImplementation(async (del) => del());
  dialog.confirmDeleteChat.mockReset().mockResolvedValue(true);
  forgetKept();
  localStorage.clear();
  api.listChats.mockResolvedValue([chat("c1"), chat("c2")]);
  api.listTaskRepos.mockResolvedValue([
    { dir: "etcd-test", path: "/wt/A-1/etcd-test", repo: "/src/etcd" },
  ]);
  api.chatsElsewhere.mockResolvedValue({ c2: "terminal" });
  api.newChat.mockResolvedValue("c9");
  api.listRepos.mockResolvedValue([
    { name: "etcd", path: "/src/etcd" },
    { name: "repo", path: "/src/repo" },
  ]);
  api.planWorktree.mockResolvedValue(planned);
  api.onSessionsChanged.mockImplementation(async (cb) => {
    sessionsChanged = cb;
    return () => {};
  });
  api.onAnalysisProgress.mockResolvedValue(() => {});
  api.getAnalysisState.mockResolvedValue(null);
  api.onChatUpdate.mockImplementation(async (cb) => {
    emit = cb;
    return () => {};
  });
});
afterEach(cleanup);

const rows = () =>
  [...document.querySelectorAll(".chat-row")].map((r) => r.textContent);
const click = async (name: string | RegExp) =>
  fireEvent.click(await screen.findByRole("button", { name }));
const esc = () => {
  const e = new KeyboardEvent("keydown", {
    key: "Escape",
    cancelable: true,
    bubbles: true,
  });
  act(() => {
    (document.activeElement ?? window).dispatchEvent(e);
  });
  return e;
};

describe("list", () => {
  it("shows chats with their state and where else they are open", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await waitFor(() =>
      expect(rows()).toEqual([
        "Title c1just now · 2 msg",
        "Title c2just now · 2 msgopen in a terminal",
      ]),
    );
    expect(screen.getByText("Pick a chat or start a new one")).toBeTruthy();
    act(() => emit({ ...update(1, []), id: "c1" }));
    expect(
      document.querySelector(".chat-row .chat-dot.working"),
    ).not.toBeNull();
  });

  it("opens a chat and reopens it after leaving", async () => {
    const { unmount } = render(
      <ChatsTab issue={issue} onOpenDiff={onOpenDiff} />,
    );
    await click(/Title c2/);
    expect(screen.getByText(/chat c2 terminal/)).toBeTruthy();
    unmount();
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    expect(await screen.findByText(/chat c2/)).toBeTruthy();
  });

  it("New chat opens at once, without a repository", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await screen.findByText("Title c1");
    api.listChats.mockResolvedValue([
      chat("c9", { title: null, last_activity: null, user_messages: 0 }),
      chat("c1"),
    ]);
    await click("+ New chat");
    expect(api.newChat).toHaveBeenCalledWith("A-1");
    expect(await screen.findByText(/chat c9/)).toBeTruthy();
    await waitFor(() => expect(rows()[0]).toBe("New chat"));
  });

  it("says why it cannot load", async () => {
    api.listChats.mockRejectedValue({ code: "error", message: "nope" });
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    expect((await screen.findByRole("alert")).textContent).toContain("nope");
  });
});

describe("deleting", () => {
  const rightClick = async (name: RegExp) =>
    fireEvent.contextMenu(await screen.findByRole("button", { name }));

  it("deletes the open chat after asking", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await click(/Title c1/);
    api.listChats.mockResolvedValue([chat("c2")]);
    await rightClick(/Title c1/);
    await waitFor(() => expect(api.deleteChat).toHaveBeenCalledWith("c1"));
    expect(dialog.confirmDeleteChat).toHaveBeenCalledWith("Title c1", false);
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(screen.getByText("Pick a chat or start a new one")).toBeTruthy();
  });

  it("closes the open chat once the list no longer has it", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await click(/Title c1/);
    api.listChats.mockResolvedValue([chat("c2")]);
    act(() => sessionsChanged());
    expect(
      await screen.findByText("Pick a chat or start a new one"),
    ).toBeTruthy();
  });

  it("says that a chat opened from elsewhere is not there", async () => {
    keep("open/A-1", "deleted");
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    expect(await screen.findByText(/This chat was deleted/)).toBeTruthy();
    fireEvent.click(screen.getByText("Title c1"));
    expect(screen.queryByText(/This chat was deleted/)).toBeNull();
    // One deleted right here needs no telling.
    fireEvent.contextMenu(screen.getAllByText("Title c1")[0]);
    await waitFor(() => expect(api.deleteChat).toHaveBeenCalledWith("c1"));
    expect(await screen.findByText(/^Pick a chat/)).toBeTruthy();
  });

  it("closes the deleted chat also when the tab was left meanwhile", async () => {
    let done = () => {};
    api.deleteChat.mockReturnValue(
      new Promise<void>((r) => {
        done = r;
      }),
    );
    const { unmount } = render(
      <ChatsTab issue={issue} onOpenDiff={onOpenDiff} />,
    );
    await click(/Title c1/);
    await rightClick(/Title c1/);
    await waitFor(() => expect(api.deleteChat).toHaveBeenCalled());
    unmount();
    await act(async () => done());
    api.listChats.mockResolvedValue([chat("c2")]);
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    expect(
      await screen.findByText("Pick a chat or start a new one"),
    ).toBeTruthy();
  });

  it("says a running chat is stopped", async () => {
    api.listChats.mockResolvedValue([chat("c1", { state: "finished" })]);
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await rightClick(/Title c1/);
    await waitFor(() =>
      expect(dialog.confirmDeleteChat).toHaveBeenCalledWith("Title c1", true),
    );
  });

  it("keeps the chat when the user says no", async () => {
    dialog.confirmDeleteChat.mockResolvedValue(false);
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await click(/Title c1/);
    await rightClick(/Title c2/);
    await waitFor(() => expect(dialog.confirmDeleteChat).toHaveBeenCalled());
    expect(api.deleteChat).not.toHaveBeenCalled();
    expect(rows()).toHaveLength(2);
    expect(screen.getByText(/chat c1/)).toBeTruthy();
  });

  it("asks to stop a working chat first", async () => {
    api.listChats.mockResolvedValue([chat("c1", { state: "working" })]);
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await rightClick(/Title c1/);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "Stop the chat",
    );
    expect(dialog.confirmDeleteChat).not.toHaveBeenCalled();
    expect(api.deleteChat).not.toHaveBeenCalled();
  });

  it("says why it could not delete", async () => {
    api.deleteChat.mockRejectedValue({ code: "busy", message: "Stop it" });
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await rightClick(/Title c2/);
    expect((await screen.findByRole("alert")).textContent).toContain("Stop it");
    expect(rows()).toHaveLength(2);
  });
});

describe("repositories", () => {
  const pick = async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    fireEvent.click(await screen.findByText("1 repository"));
    await click("+ Add…");
    await click("repo");
    return screen.findByRole("button", { name: "Create" });
  };

  it("adds one with exactly the plan the user saw and starts nothing", async () => {
    fireEvent.click(await pick());
    await waitFor(() =>
      expect(api.createWorktree).toHaveBeenCalledWith(
        "A-1",
        "/src/repo",
        undefined,
        planned,
      ),
    );
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Create" })).toBeNull(),
    );
    expect(api.listTaskRepos).toHaveBeenCalledTimes(2);
    expect(api.newChat).not.toHaveBeenCalled();
    expect(screen.getByText("etcd-test")).toBeTruthy();
  });

  it("re-plans and asks again on plan_changed", async () => {
    api.createWorktree.mockRejectedValue({
      code: "plan_changed",
      message: "The plan has changed, please confirm again",
    });
    const create = await pick();
    api.planWorktree.mockResolvedValue({ kind: "Reuse", path: "/wt/A-1/repo" });
    fireEvent.click(create);
    expect(await screen.findByRole("button", { name: "Use it" })).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("has changed");
    expect(api.createWorktree).toHaveBeenCalledTimes(1);
  });

  it("closes the dialog when it fails otherwise", async () => {
    api.createWorktree.mockRejectedValue({ code: "error", message: "git no" });
    fireEvent.click(await pick());
    expect((await screen.findByRole("alert")).textContent).toContain("git no");
    expect(screen.queryByRole("button", { name: "Create" })).toBeNull();
  });

  it("suggests what the analysis picked, also when it finishes now", async () => {
    let progress: (s: unknown) => void = () => {};
    api.onAnalysisProgress.mockImplementation(async (cb) => {
      progress = cb;
      return () => {};
    });
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    fireEvent.click(await screen.findByText("1 repository"));
    await click("+ Add…");
    await screen.findByRole("button", { name: "repo" });
    const repos = [{ name: "repo", why: "the client lives here" }];
    act(() => progress({ key: "B-2", outdated: false, repos }));
    expect(screen.queryByText("the client lives here")).toBeNull();
    act(() => progress({ key: "A-1", outdated: true, repos }));
    expect(screen.getByText("the client lives here")).toBeTruthy();
    expect(screen.getByText("Suggested by analysis · outdated")).toBeTruthy();
  });
});

describe("Escape", () => {
  it("closes the confirmation, then the picker, and never leaves the task", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    fireEvent.click(await screen.findByText("1 repository"));
    await click("+ Add…");
    await click("repo");
    await screen.findByRole("button", { name: "Create" });
    expect(document.querySelector("[data-no-swipe]")).toBeTruthy();
    expect(esc().defaultPrevented).toBe(true);
    expect(screen.queryByRole("button", { name: "Create" })).toBeNull();
    expect(screen.getByPlaceholderText("Search repositories…")).toBeTruthy();
    expect(esc().defaultPrevented).toBe(true);
    expect(screen.queryByPlaceholderText("Search repositories…")).toBeNull();
    expect(document.querySelector("[data-no-swipe]")).toBeNull();
    expect(esc().defaultPrevented).toBe(true);
  });

  it("closes the confirmation at the very moment it appears", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    fireEvent.click(await screen.findByText("1 repository"));
    await click("+ Add…");
    const repo = await screen.findByRole("button", { name: "repo" });
    const create = () => screen.queryByRole("button", { name: "Create" });
    // Told of the change before effects that wait for the paint have run.
    const pressed = new Promise<void>((done) => {
      const seen = new MutationObserver(() => {
        if (!create()) return;
        seen.disconnect();
        esc();
        done();
      });
      seen.observe(document.body, { childList: true, subtree: true });
    });
    fireEvent.click(repo);
    await waitFor(() => pressed);
    expect(create()).toBeNull();
    expect(screen.getByPlaceholderText("Search repositories…")).toBeTruthy();
  });

  it("is left to a dialog on top", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    fireEvent.click(await screen.findByText("1 repository"));
    await click("+ Add…");
    const dialog = document.createElement("dialog");
    dialog.setAttribute("open", "");
    document.body.append(dialog);
    expect(esc().defaultPrevented).toBe(false);
    dialog.remove();
    expect(screen.getByPlaceholderText("Search repositories…")).toBeTruthy();
  });

  it("is left to what takes it inside the chat", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await click(/Title c1/);
    const box = screen.getByRole("textbox", { name: "Message" });
    box.focus();
    box.addEventListener("keydown", (e) => e.preventDefault(), { once: true });
    esc();
    expect(document.activeElement).toBe(box);
    esc();
    expect(document.activeElement).not.toBe(box);
  });

  it("moves the focus from the chat to its row", async () => {
    render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
    await click(/Title c1/);
    screen.getByRole("textbox", { name: "Message" }).focus();
    expect(esc().defaultPrevented).toBe(true);
    expect(document.activeElement?.textContent).toContain("Title c1");
  });
});

it("links files of the task's repositories to the diff", async () => {
  render(<ChatsTab issue={issue} onOpenDiff={onOpenDiff} />);
  await click(/Title c1/);
  await click("diff etcd-test/a/b.go");
  expect(onOpenDiff).toHaveBeenCalledWith(
    { dir: "etcd-test", path: "/wt/A-1/etcd-test", repo: "/src/etcd" },
    "a/b.go",
  );
  expect(screen.queryByText("diff notes.md")).toBeNull();
});
