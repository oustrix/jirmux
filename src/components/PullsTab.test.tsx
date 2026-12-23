import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Issue, RepoPulls, Step, TaskBranch } from "../api";
import { repoKey } from "../diffPlace";
import { forgetKept, useKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPulls: vi.fn(),
  pushBranch: vi.fn(),
  fetchTaskRepos: vi.fn(),
  openUrl: vi.fn(),
  listChats: vi.fn(),
  newChat: vi.fn(),
  sendChatMessage: vi.fn(),
}));
vi.mock("../api", () => api);

import PullsTab from "./PullsTab";

const issue = { key: "K-1", summary: "Do it" } as Issue;
const F = "feature/K-1";
const step = (from: string, to: string, over: Partial<Step> = {}): Step => ({
  from,
  to,
  state: "waiting",
  pr: null,
  promotion: from === "test",
  brings: null,
  ...over,
});
const branch = (over: Partial<TaskBranch> = {}): TaskBranch => ({
  id: "/r/api\nK-1",
  name: "K-1",
  worktree: { dir: "api", path: "/wt/K-1/api", repo: "/r/api" },
  tip: "abc",
  remote: F,
  renamable: false,
  published: true,
  to_push: 0,
  behind: 0,
  uncommitted: 0,
  push: "nothing",
  targets: ["test", "master"],
  steps: [step(F, "test", { state: "ready" }), step("test", "master")],
  ...over,
});
const repo = (...branches: TaskBranch[]): RepoPulls => ({
  name: "api",
  path: "/r/api",
  origin: "IAAS/api",
  fetched: null,
  error: null,
  branches,
  detached: [],
});
const unpushed = (over: Partial<TaskBranch> = {}) =>
  branch({
    renamable: true,
    published: false,
    to_push: 4,
    push: "ready",
    steps: [step(F, "test", { state: "unpushed" }), step("test", "master")],
    ...over,
  });

const onOpenChat = vi.fn();
const onOpenDiff = vi.fn();
const show = () =>
  render(
    <PullsTab issue={issue} onOpenChat={onOpenChat} onOpenDiff={onOpenDiff} />,
  );
const button = (name: string | RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const asks = () =>
  screen.getAllByRole<HTMLButtonElement>("button", {
    name: "Ask for a pull request ▾",
  });

beforeEach(() => {
  api.getPulls.mockResolvedValue([repo(branch())]);
  api.pushBranch.mockResolvedValue(undefined);
  api.fetchTaskRepos.mockResolvedValue({});
  api.openUrl.mockResolvedValue(undefined);
  api.listChats.mockResolvedValue([]);
  api.newChat.mockResolvedValue("new");
  api.sendChatMessage.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  forgetKept();
  localStorage.clear();
  vi.resetAllMocks();
});

describe("push", () => {
  it("goes to the suggested name with the commit that was shown", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed({ uncommitted: 2 }))]);
    show();
    expect(await screen.findByText("2 uncommitted files")).toBeTruthy();
    expect(asks().map((b) => b.disabled)).toEqual([true, true]);
    api.getPulls.mockResolvedValue([repo(branch())]);
    fireEvent.click(button("Push"));
    expect(api.pushBranch).toHaveBeenCalledWith(
      "K-1",
      "/r/api",
      expect.objectContaining({ name: "K-1", tip: "abc" }),
      F,
    );
    expect(await screen.findByText("pushed")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Push" })).toBeNull();
    expect(asks().map((b) => b.disabled)).toEqual([false, true]);
  });

  it("keeps a typed name while the user is elsewhere", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed())]);
    const { unmount } = show();
    const input = () => screen.findByRole("textbox");
    fireEvent.change(await input(), { target: { value: " fix/K-1 " } });
    unmount();
    show();
    await input();
    fireEvent.click(button("Push"));
    expect(api.pushBranch.mock.calls[0][3]).toBe("fix/K-1");
    await waitFor(() => expect(api.getPulls).toHaveBeenCalledTimes(3));
    // The old list still offers the push: it must not go to another name.
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    expect(api.pushBranch.mock.calls[1][3]).toBe("fix/K-1");
  });

  it("is not started twice, also after leaving the tab", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed())]);
    let done = () => {};
    api.pushBranch.mockReturnValue(
      new Promise<void>((resolve) => {
        done = resolve;
      }),
    );
    const { unmount } = show();
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    unmount();
    show();
    const busy = await screen.findByRole<HTMLButtonElement>("button", {
      name: "Pushing…",
    });
    expect(busy.disabled).toBe(true);
    done();
    expect(await screen.findByRole("button", { name: "Push" })).toBeTruthy();
  });

  it("tells what went wrong and what git said", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed())]);
    api.pushBranch.mockRejectedValue({
      code: "git_failed",
      message: "Add the key",
      detail: "Permission denied (publickey).",
    });
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Add the key");
    expect(alert.textContent).toContain("Permission denied (publickey).");
    fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("is offered when origin has the commits but not the branch", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed({ to_push: 0 }))]);
    show();
    expect(await screen.findByText("not on origin yet")).toBeTruthy();
    expect(button("Push").disabled).toBe(false);
  });

  it("is not offered for a base branch or without origin", async () => {
    const base = branch({ name: "test", push: "base", to_push: 3, steps: [] });
    const lost = branch({ push: "no_origin", steps: [] });
    api.getPulls.mockResolvedValue([
      repo(base),
      { ...repo(lost), name: "web", path: "/r/web", origin: null },
    ]);
    show();
    expect(await screen.findByText(/a base branch/)).toBeTruthy();
    expect(screen.getByText("no origin to push to")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Push" })).toBeNull();
  });
});

describe("the way to master", () => {
  it("shows pull requests and what a promotion brings", async () => {
    const url = "https://h/pull-requests/41";
    const steps = [
      step(F, "test", { state: "done", pr: { id: 41, url } }),
      step("test", "master", {
        state: "ready",
        brings: { commits: 7, own: 3 },
      }),
    ];
    api.getPulls.mockResolvedValue([repo(branch({ steps }))]);
    show();
    expect(await screen.findByText("✓ in test")).toBeTruthy();
    expect(
      screen.getByText("7 commits, 3 of them from this branch"),
    ).toBeTruthy();
    fireEvent.click(button("#41 ↗"));
    expect(api.openUrl).toHaveBeenCalledWith(url);
    // Decided: the target is not a choice any more.
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("remembers another target", async () => {
    show();
    const select = await screen.findByRole("combobox");
    fireEvent.change(select, { target: { value: "master" } });
    const chosen = { "/r/api\nK-1": "master" };
    await waitFor(() =>
      expect(api.getPulls).toHaveBeenLastCalledWith("K-1", chosen),
    );
    cleanup();
    show();
    expect(api.getPulls).toHaveBeenLastCalledWith("K-1", chosen);
  });

  it("puts local branches nobody works on aside", async () => {
    const spare = unpushed({ name: "backup/K-1", worktree: null });
    const merged = branch({
      name: "K-1-old",
      worktree: null,
      published: false,
      steps: [step("K-1-old", "test", { state: "done" })],
    });
    api.getPulls.mockResolvedValue([
      { ...repo(branch(), spare, merged), detached: ["lost"] },
    ]);
    show();
    const more = (await screen.findByText("1 more local branch")).parentElement;
    expect(more?.textContent).toContain("backup/K-1");
    expect(more?.textContent).not.toContain("K-1-old");
    expect(screen.getByText("lost is not on a branch")).toBeTruthy();
  });
});

describe("asking for a pull request", () => {
  it("sends the branches to a new chat and opens it", async () => {
    show();
    await screen.findByText("pushed");
    fireEvent.click(asks()[0]);
    fireEvent.click(await screen.findByRole("button", { name: "+ New chat" }));
    await waitFor(() => expect(onOpenChat).toHaveBeenCalledWith("new"));
    const [id, , text, anyway] = api.sendChatMessage.mock.calls[0];
    expect([id, anyway]).toEqual(["new", false]);
    expect(text).toContain(`IAAS/api, from \`${F}\` to \`test\``);
    expect(text).toContain("/wt/K-1/api");
    expect(text).toContain("do not push");
    expect(text).toContain("It is for K-1");
  });

  it("asks before writing to a chat that is open elsewhere", async () => {
    const steps = [
      step(F, "test", { state: "done" }),
      step("test", "master", { state: "ready" }),
    ];
    api.getPulls.mockResolvedValue([repo(branch({ steps }))]);
    api.listChats.mockResolvedValue([
      { id: "c1", title: "Fix", state: "not_running", last_activity: null },
    ]);
    api.sendChatMessage.mockRejectedValueOnce({
      code: "open_elsewhere",
      message: "This chat is open elsewhere",
    });
    show();
    await screen.findByText("✓ in test");
    fireEvent.click(asks()[0]);
    fireEvent.click(await screen.findByRole("button", { name: /Fix/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Send anyway" }));
    await waitFor(() => expect(onOpenChat).toHaveBeenCalledWith("c1"));
    expect(api.sendChatMessage).toHaveBeenLastCalledWith(
      "c1",
      issue,
      expect.stringContaining("not only K-1"),
      true,
    );
  });

  it("can be done again: a pull request may have been declined", async () => {
    const steps = [
      step(F, "test", { state: "open", pr: { id: 5, url: null } }),
    ];
    api.getPulls.mockResolvedValue([repo(branch({ steps }))]);
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Ask again ▾" }));
    expect(screen.getByRole("button", { name: "+ New chat" })).toBeTruthy();
    expect(screen.getByText("#5")).toBeTruthy();
  });
});

it("tells when git failed", async () => {
  api.getPulls.mockResolvedValue([{ ...repo(), error: "no such folder" }]);
  show();
  expect((await screen.findByRole("alert")).textContent).toBe("no such folder");
});

it("fetches only on a click and tells what failed", async () => {
  show();
  await screen.findByText(/is not known/);
  expect(api.fetchTaskRepos).not.toHaveBeenCalled();
  api.fetchTaskRepos.mockResolvedValue({
    "/r/api": { code: "git_failed", message: "Check the VPN" },
  });
  fireEvent.click(button("Refresh"));
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Check the VPN",
  );
  expect(api.getPulls).toHaveBeenCalledTimes(2);
});

const Shown = () => <i>{useKept(repoKey("K-1"), "none")[0]}</i>;

it("shows the diff of the branch's worktree", async () => {
  render(<Shown />);
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Show diff" }));
  expect(onOpenDiff).toHaveBeenCalled();
  expect(screen.getByText("api", { selector: "i" })).toBeTruthy();
});
