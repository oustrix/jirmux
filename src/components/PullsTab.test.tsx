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
  loadPullRequests: vi.fn(),
  draftPullRequest: vi.fn(),
  createPullRequest: vi.fn(),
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
  hosting: "ready",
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

const onConnectBitbucket = vi.fn();
const onOpenDiff = vi.fn();
const show = () =>
  render(
    <PullsTab
      issue={issue}
      onOpenDiff={onOpenDiff}
      onConnectBitbucket={onConnectBitbucket}
    />,
  );
const button = (name: string | RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
/** Bitbucket was asked when the tab opened, and told. */
const loaded = () => screen.findByRole("button", { name: "Refresh" });
const creates = () =>
  screen.getAllByRole<HTMLButtonElement>("button", {
    name: "Create pull request",
  });

beforeEach(() => {
  api.getPulls.mockResolvedValue([repo(branch())]);
  api.pushBranch.mockResolvedValue(undefined);
  api.fetchTaskRepos.mockResolvedValue({});
  api.openUrl.mockResolvedValue(undefined);
  api.loadPullRequests.mockResolvedValue({});
  api.createPullRequest.mockResolvedValue(undefined);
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
    expect(creates().map((b) => b.disabled)).toEqual([true, true]);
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
    await waitFor(() =>
      expect(creates().map((b) => b.disabled)).toEqual([false, true]),
    );
  });

  it("keeps a typed name while the user is elsewhere", async () => {
    api.getPulls.mockResolvedValue([repo(unpushed())]);
    const { unmount } = show();
    const input = () => screen.findByRole("textbox");
    fireEvent.change(await input(), { target: { value: " fix/K-1 " } });
    unmount();
    show();
    await input();
    await loaded();
    const reads = api.getPulls.mock.calls.length;
    fireEvent.click(button("Push"));
    expect(api.pushBranch.mock.calls[0][3]).toBe("fix/K-1");
    await waitFor(() => expect(api.getPulls).toHaveBeenCalledTimes(reads + 1));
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

describe("creating a pull request", () => {
  const ann = { name: "ann", display_name: "Ann A" };
  const bob = { name: "bob", display_name: "Bob B" };
  beforeEach(() => {
    api.draftPullRequest.mockResolvedValue({
      title: "K-1 Do it",
      description: "- one",
      reviewers: [ann, bob],
      reviewers_error: null,
    });
  });
  const openForm = async () => {
    await waitFor(() => expect(creates()[0].disabled).toBe(false));
    fireEvent.click(creates()[0]);
    return screen.findByLabelText<HTMLInputElement>("Title");
  };

  it("sends what stands in the form, only on Create", async () => {
    show();
    const title = await openForm();
    expect(title.value).toBe("K-1 Do it");
    fireEvent.change(title, { target: { value: " K-1 Better " } });
    fireEvent.click(screen.getByLabelText("Ann A"));
    expect(api.createPullRequest).not.toHaveBeenCalled();
    fireEvent.click(button("Create"));
    await waitFor(() => expect(screen.queryByLabelText("Title")).toBeNull());
    expect(api.createPullRequest).toHaveBeenCalledWith(
      "K-1",
      "/r/api",
      expect.objectContaining({ from: F, to: "test" }),
      "K-1 Better",
      "- one",
      ["bob"],
    );
  });

  it("keeps the form after leaving the tab and after a failure", async () => {
    api.createPullRequest.mockRejectedValue({
      code: "error",
      message: "Only one may be open",
    });
    const { unmount } = show();
    fireEvent.change(await openForm(), { target: { value: "Mine" } });
    unmount();
    show();
    const title = await screen.findByLabelText<HTMLInputElement>("Title");
    expect(title.value).toBe("Mine");
    await loaded();
    const reads = api.getPulls.mock.calls.length;
    fireEvent.click(button("Create"));
    expect(await screen.findByText(/Only one may be open/)).toBeTruthy();
    expect(screen.getByLabelText("Title")).toBeTruthy();
    // It may be there already.
    await waitFor(() => expect(api.getPulls).toHaveBeenCalledTimes(reads + 1));
    await waitFor(() => expect(button("Cancel").disabled).toBe(false));
    fireEvent.click(button("Cancel"));
    expect(screen.queryByLabelText("Title")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("holds a kept form back until Bitbucket told what is there", async () => {
    const { unmount } = show();
    await openForm();
    unmount();
    let told = (_: object) => {};
    api.loadPullRequests.mockReturnValue(
      new Promise((resolve) => {
        told = resolve;
      }),
    );
    show();
    const title = await screen.findByLabelText<HTMLInputElement>("Title");
    expect([button("Create").disabled, title.disabled]).toEqual([true, false]);
    told({});
    await waitFor(() => expect(button("Create").disabled).toBe(false));
  });

  it("forgets the text of a pull request that is there now", async () => {
    show();
    await openForm();
    const state = (state: Step["state"]) =>
      api.getPulls.mockResolvedValue([
        repo(branch({ steps: [step(F, "test", { state })] })),
      ]);
    for (const next of ["open", "ready"] as const) {
      state(next);
      fireEvent.click(button("Refresh"));
      await waitFor(() =>
        expect(
          screen.queryAllByRole("button", { name: /^Create/ }),
        ).toHaveLength(next === "open" ? 0 : 1),
      );
      await loaded();
    }
    expect(screen.queryByLabelText("Title")).toBeNull();
  });

  it("waits until Bitbucket told what is there", async () => {
    let told = (_: object) => {};
    api.loadPullRequests.mockReturnValue(
      new Promise((resolve) => {
        told = resolve;
      }),
    );
    show();
    await screen.findByText("pushed");
    expect(creates()[0].disabled).toBe(true);
    told({ "/r/api": { code: "error", message: "No such repository" } });
    expect(await screen.findByText("No such repository")).toBeTruthy();
    expect(creates()[0].disabled).toBe(false);
  });

  it("is not offered for an open one or without Bitbucket", async () => {
    const steps = [
      step(F, "test", { state: "open", pr: { id: 5, url: null } }),
    ];
    api.getPulls.mockResolvedValue([
      repo(branch({ steps })),
      { ...repo(branch()), path: "/r/web", hosting: "elsewhere" },
      { ...repo(branch()), path: "/r/db", hosting: "not_connected" },
    ]);
    show();
    expect(await screen.findByText("#5")).toBeTruthy();
    expect(screen.getByText("not on the connected Bitbucket")).toBeTruthy();
    expect(
      screen.queryByRole("button", { name: "Create pull request" }),
    ).toBeNull();
    fireEvent.click(button("Connect…"));
    expect(onConnectBitbucket).toHaveBeenCalled();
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
  await loaded();
  expect(api.loadPullRequests).toHaveBeenCalledTimes(1);
  expect(api.fetchTaskRepos).not.toHaveBeenCalled();
  api.fetchTaskRepos.mockResolvedValue({
    "/r/api": { code: "git_failed", message: "Check the VPN" },
  });
  fireEvent.click(button("Refresh"));
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Check the VPN",
  );
  // Bitbucket is asked all the same.
  await waitFor(() => expect(api.loadPullRequests).toHaveBeenCalledTimes(2));
});

const Shown = () => <i>{useKept(repoKey("K-1"), "none")[0]}</i>;

it("shows the diff of the branch's worktree", async () => {
  render(<Shown />);
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Show diff" }));
  expect(onOpenDiff).toHaveBeenCalled();
  expect(screen.getByText("api", { selector: "i" })).toBeTruthy();
});
