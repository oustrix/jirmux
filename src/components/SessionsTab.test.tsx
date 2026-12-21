import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Issue, WorktreePlan } from "../api";

const api = vi.hoisted(() => ({
  getTaskSessions: vi.fn(),
  refreshSessions: vi.fn(),
  listRepos: vi.fn(),
  planWorktree: vi.fn(),
  createWorktreeAndStart: vi.fn(),
  startSession: vi.fn(),
  resumeSession: vi.fn(),
  openInJira: vi.fn(),
  onSessionsChanged: vi.fn(),
  getAnalysisState: vi.fn(),
  onAnalysisProgress: vi.fn(),
}));
vi.mock("../api", () => api);

import SessionsTab from "./SessionsTab";

const issue: Issue = {
  key: "A-1",
  summary: "Do the thing",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Task",
  priority: null,
  updated: "",
  sprints: [],
};
const repo = { name: "repo", path: "/src/repo" };
const planned: WorktreePlan = {
  kind: "AddExistingBranch",
  path: "/wt/A-1/repo",
  branch: "A-1",
};

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
  api.refreshSessions.mockResolvedValue(undefined);
  api.getTaskSessions.mockResolvedValue([]);
  api.listRepos.mockResolvedValue([repo]);
  api.planWorktree.mockResolvedValue(planned);
  api.onSessionsChanged.mockResolvedValue(() => {});
  api.getAnalysisState.mockResolvedValue(null);
  api.onAnalysisProgress.mockResolvedValue(() => {});
  localStorage.clear();
});
afterEach(cleanup);

/** Opens the panel for a task without sessions and confirms nothing yet. */
const openAndPickRepo = async () => {
  render(<SessionsTab issue={issue} />);
  fireEvent.click(await screen.findByRole("button", { name: "repo" }));
  return screen.findByRole("button", { name: "Create and start" });
};

describe("SessionsTab worktree confirmation", () => {
  it("creates the worktree with exactly the plan the user saw", async () => {
    api.createWorktreeAndStart.mockResolvedValue("/wt/A-1/repo");
    fireEvent.click(await openAndPickRepo());

    await waitFor(() =>
      expect(api.createWorktreeAndStart).toHaveBeenCalledWith(
        "A-1",
        "Do the thing",
        "/src/repo",
        undefined,
        planned,
      ),
    );
    expect(api.planWorktree).toHaveBeenCalledWith("A-1", "/src/repo");
    // the dialog closes and sessions are reloaded
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Create and start" }),
      ).toBeNull(),
    );
    expect(api.getTaskSessions).toHaveBeenCalledTimes(2);
  });

  it("re-plans and asks again when the backend says plan_changed", async () => {
    const fresh: WorktreePlan = { kind: "Reuse", path: "/wt/A-1/repo" };
    api.createWorktreeAndStart.mockRejectedValue({
      code: "plan_changed",
      message: "The plan has changed, please confirm again",
    });
    fireEvent.click(await openAndPickRepo());
    api.planWorktree.mockResolvedValue(fresh);

    // the fresh plan is shown for a new confirmation instead of being applied
    expect(await screen.findByRole("button", { name: "Start" })).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain(
      "The plan has changed",
    );
    expect(api.createWorktreeAndStart).toHaveBeenCalledTimes(1);
    expect(api.planWorktree).toHaveBeenCalledTimes(2);
  });

  it("closes the dialog and reloads when the launch fails otherwise", async () => {
    api.createWorktreeAndStart.mockRejectedValue({
      code: "error",
      message: "rex not found",
    });
    fireEvent.click(await openAndPickRepo());

    expect((await screen.findByRole("alert")).textContent).toContain(
      "rex not found",
    );
    expect(
      screen.queryByRole("button", { name: "Create and start" }),
    ).toBeNull();
    // the worktree may exist already, so sessions are reloaded
    await waitFor(() => expect(api.getTaskSessions).toHaveBeenCalledTimes(2));
  });
});

describe("SessionsTab Escape", () => {
  const esc = () => {
    const e = new KeyboardEvent("keydown", { key: "Escape", cancelable: true });
    window.dispatchEvent(e);
    return e;
  };

  it("closes the worktree confirmation and consumes the key", async () => {
    await openAndPickRepo();
    expect(esc().defaultPrevented).toBe(true);
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Create and start" }),
      ).toBeNull(),
    );
  });

  it("handles the key as soon as the confirmation is on screen", async () => {
    render(<SessionsTab issue={issue} />);
    const repoButton = await screen.findByRole("button", { name: "repo" });
    // The observer runs right after React's commit, before passive effects.
    const consumed = new Promise<boolean>((resolve) => {
      const seen = new MutationObserver(() => {
        if (!document.querySelector(".confirm")) return;
        seen.disconnect();
        resolve(esc().defaultPrevented);
      });
      seen.observe(document.body, { childList: true, subtree: true });
    });
    fireEvent.click(repoButton);
    expect(await consumed).toBe(true);
  });

  it("leaves the key alone without open dialogs", async () => {
    api.getTaskSessions.mockResolvedValue([
      { repo: "repo", path: "/wt/A-1/repo", sessions: [] },
    ]);
    render(<SessionsTab issue={issue} />);
    await screen.findByText("+ Add repository…");
    expect(esc().defaultPrevented).toBe(false);
  });
});

describe("SessionsTab swipe", () => {
  it("is off while the worktree confirmation is open", async () => {
    await openAndPickRepo();
    expect(document.querySelector("[data-no-swipe]")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(document.querySelector("[data-no-swipe]")).toBeNull(),
    );
  });
});

describe("SessionsTab analysis suggestions", () => {
  it("suggests the analysis's repositories, outdated or not", async () => {
    api.getAnalysisState.mockResolvedValue({
      outdated: true,
      repos: [{ name: "repo", why: "the client lives here" }],
    });
    render(<SessionsTab issue={issue} />);
    await screen.findByText("the client lives here");
    expect(screen.getByText("Suggested by analysis · outdated")).toBeTruthy();
    expect(api.getAnalysisState).toHaveBeenCalledWith("A-1");
  });

  it("keeps the plain picker when the analysis cannot be read", async () => {
    api.getAnalysisState.mockRejectedValue({ code: "error", message: "nope" });
    render(<SessionsTab issue={issue} />);
    await screen.findByRole("button", { name: "repo" });
    expect(screen.queryByText(/Suggested by analysis/)).toBeNull();
    expect(screen.queryByText("nope")).toBeNull();
  });

  it("picks up an analysis that finishes while the tab is open", async () => {
    let emit: (s: unknown) => void = () => {};
    api.onAnalysisProgress.mockImplementation(async (cb) => {
      emit = cb;
      return () => {};
    });
    render(<SessionsTab issue={issue} />);
    await screen.findByRole("button", { name: "repo" });
    act(() =>
      emit({
        key: "A-1",
        outdated: false,
        repos: [{ name: "repo", why: "fresh reason" }],
      }),
    );
    await screen.findByText("fresh reason");
    expect(screen.getByText("Suggested by analysis")).toBeTruthy();
  });

  it("ignores progress of another task", async () => {
    let emit: (s: unknown) => void = () => {};
    api.onAnalysisProgress.mockImplementation(async (cb) => {
      emit = cb;
      return () => {};
    });
    render(<SessionsTab issue={issue} />);
    await screen.findByRole("button", { name: "repo" });
    act(() =>
      emit({
        key: "B-2",
        outdated: false,
        repos: [{ name: "repo", why: "x" }],
      }),
    );
    expect(screen.queryByText(/Suggested by analysis/)).toBeNull();
  });
});
