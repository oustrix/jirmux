import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Issue, IssueDetails } from "../api";

const api = vi.hoisted(() => ({
  getIssueDetails: vi.fn(),
  openUrl: vi.fn(),
  getTaskSessions: vi.fn(),
  refreshSessions: vi.fn(),
  listRepos: vi.fn(),
  planWorktree: vi.fn(),
  createWorktreeAndStart: vi.fn(),
  startSession: vi.fn(),
  resumeSession: vi.fn(),
  openInJira: vi.fn(),
  onSessionsChanged: vi.fn(),
  getAnalysis: vi.fn(),
  getAnalysisState: vi.fn(),
  onAnalysisProgress: vi.fn(),
  onAnalysisQueue: vi.fn(),
}));
vi.mock("../api", () => api);

import TaskView from "./TaskView";

const issue: Issue = {
  key: "A-1",
  summary: "Do the thing",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Story",
  priority: "High",
  updated: "",
  sprints: [],
};
const details: IssueDetails = {
  assignee: "Ivan",
  reporter: "Olga",
  story_points: 5,
  epic: { key: "A-100", summary: "LB 2.0" },
  labels: ["net"],
  components: ["lb"],
  due_date: "2026-12-20",
  description_html: "<p>hi</p>",
};

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
  api.getIssueDetails.mockResolvedValue(details);
  api.refreshSessions.mockResolvedValue(undefined);
  api.getTaskSessions.mockResolvedValue([]);
  api.listRepos.mockResolvedValue([{ name: "repo", path: "/src/repo" }]);
  api.planWorktree.mockResolvedValue({
    kind: "AddExistingBranch",
    path: "/wt/A-1/repo",
    branch: "A-1",
  });
  api.onSessionsChanged.mockResolvedValue(() => {});
  api.getAnalysisState.mockResolvedValue(null);
  api.onAnalysisProgress.mockResolvedValue(() => {});
  localStorage.clear();
});
afterEach(cleanup);

const show = (
  props: Partial<{
    sessionCount: number;
    boardError: string | null;
    onBack: () => void;
  }>,
) =>
  render(
    <TaskView
      issue={issue}
      sessionCount={props.sessionCount ?? 0}
      boardError={props.boardError ?? null}
      onBack={props.onBack ?? vi.fn()}
    />,
  );

describe("TaskView", () => {
  it("labels the task's kind in the header", () => {
    const { container } = show({});
    const label = container.querySelector(".task-head .kind-label");
    expect(label?.textContent).toBe("Story");
    expect(label?.classList.contains("kind-other")).toBe(true);
  });

  it("renders header, props and Description by default", async () => {
    show({});
    expect(screen.getByText("A-1")).toBeTruthy();
    expect(screen.getByText("Do the thing")).toBeTruthy();
    expect(screen.getByText("In Progress")).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Description" }).ariaSelected).toBe(
      "true",
    );
    expect(await screen.findByText("Ivan")).toBeTruthy();
    expect(screen.getByText("Olga")).toBeTruthy();
    expect(screen.getByText("5")).toBeTruthy();
    expect(screen.getByText("A-100 LB 2.0")).toBeTruthy();
    expect(screen.getByText("net")).toBeTruthy();
    expect(screen.getByText("20 Dec 2026")).toBeTruthy();
    expect(screen.queryByText("Created")).toBeNull();
    expect(screen.queryByText("Updated")).toBeNull();
    expect(screen.getByText("hi")).toBeTruthy();
    expect(api.getIssueDetails).toHaveBeenCalledWith("A-1");
  });

  it("has_analysis_tab", async () => {
    api.getAnalysis.mockResolvedValue({
      state: null,
      html: null,
      queue_position: null,
      repo_root_set: true,
      auto_enabled: true,
    });
    api.onAnalysisProgress.mockResolvedValue(() => {});
    api.onAnalysisQueue.mockResolvedValue(() => {});
    show({});
    fireEvent.click(screen.getByRole("tab", { name: "Analysis" }));
    expect(await screen.findByText("Not analysed yet")).toBeTruthy();
  });

  it("switches to Sessions", async () => {
    show({});
    fireEvent.click(screen.getByRole("tab", { name: /Sessions/ }));
    await waitFor(() =>
      expect(api.getTaskSessions).toHaveBeenCalledWith("A-1"),
    );
  });

  it("shows session count next to Sessions", () => {
    show({ sessionCount: 3 });
    expect(screen.getByRole("tab", { name: /Sessions/ }).textContent).toContain(
      "3",
    );
  });

  it("Escape goes back", () => {
    const onBack = vi.fn();
    show({ onBack });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("Escape closes the repo picker first", async () => {
    const onBack = vi.fn();
    show({ onBack });
    fireEvent.click(screen.getByRole("tab", { name: /Sessions/ }));
    fireEvent.click(await screen.findByRole("button", { name: "repo" }));
    await screen.findByRole("button", { name: "Create and start" });
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Create and start" }),
      ).toBeNull(),
    );
    expect(onBack).not.toHaveBeenCalled();
  });

  it("marks a failing details poll in the header", async () => {
    api.getIssueDetails.mockRejectedValue({
      code: "error",
      message: "Jira: HTTP 503",
    });
    show({});
    expect((await screen.findByRole("tooltip")).textContent).toBe(
      "Jira: HTTP 503",
    );
  });

  it("marks a failing board poll in the header", async () => {
    show({ boardError: "Jira: network: timeout" });
    await screen.findByText("Ivan");
    expect(screen.getByRole("tooltip").textContent).toBe(
      "Jira: network: timeout",
    );
  });

  it("takes status, type, priority and summary from the board", async () => {
    show({});
    await screen.findByText("Ivan");
    expect(screen.getByText("Do the thing")).toBeTruthy();
    expect(screen.getByText("In Progress")).toBeTruthy();
    expect(screen.getByText("Story", { selector: ".prop span" })).toBeTruthy();
    expect(screen.getByText("High")).toBeTruthy();
  });

  it("back button goes back", () => {
    const onBack = vi.fn();
    show({ onBack });
    fireEvent.click(screen.getByRole("button", { name: "← Board" }));
    expect(onBack).toHaveBeenCalledTimes(1);
  });
});
