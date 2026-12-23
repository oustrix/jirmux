import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useContext } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Issue, IssueDetails } from "../api";
import { DiffLink } from "../diffLink";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getIssueDetails: vi.fn(),
  openUrl: vi.fn(),
  listChats: vi.fn(),
  listTaskRepos: vi.fn(),
  chatsElsewhere: vi.fn(),
  onChatUpdate: vi.fn(),
  refreshSessions: vi.fn(),
  listRepos: vi.fn(),
  planWorktree: vi.fn(),
  createWorktree: vi.fn(),
  openInJira: vi.fn(),
  watchChat: vi.fn(),
  onSessionsChanged: vi.fn(),
  getAnalysis: vi.fn(),
  getAnalysisState: vi.fn(),
  onAnalysisProgress: vi.fn(),
  onAnalysisQueue: vi.fn(),
  getChanges: vi.fn(),
  getFileDiff: vi.fn(),
  newChat: vi.fn(),
  sendChatMessage: vi.fn(),
  pipelines: vi.fn(),
  getPipeline: vi.fn(),
  onPipelineChanged: vi.fn(),
}));
vi.mock("../api", () => api);
vi.mock("./ChatView", () => ({
  default: function Chat({ id }: { id: string }) {
    const open = useContext(DiffLink)("api/b.txt");
    return (
      <div>
        chat {id}
        {open && (
          <button type="button" onClick={open}>
            Open in Diff
          </button>
        )}
      </div>
    );
  },
}));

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
  api.listChats.mockResolvedValue([]);
  api.listTaskRepos.mockResolvedValue([]);
  api.chatsElsewhere.mockResolvedValue({});
  api.onChatUpdate.mockResolvedValue(() => {});
  api.listRepos.mockResolvedValue([{ name: "repo", path: "/src/repo" }]);
  api.planWorktree.mockResolvedValue({
    kind: "AddExistingBranch",
    path: "/wt/A-1/repo",
    branch: "A-1",
  });
  api.onSessionsChanged.mockResolvedValue(() => {});
  api.getAnalysisState.mockResolvedValue(null);
  api.pipelines.mockResolvedValue([]);
  api.onPipelineChanged.mockResolvedValue(() => {});
  api.onAnalysisProgress.mockResolvedValue(() => {});
  localStorage.clear();
  forgetKept();
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(cleanup);

const show = (
  props: Partial<{
    chatCount: number;
    boardError: string | null;
    jump: number;
    onBack: () => void;
  }>,
) =>
  render(
    <TaskView
      issue={issue}
      chatCount={props.chatCount ?? 0}
      boardError={props.boardError ?? null}
      jump={props.jump ?? 0}
      onBack={props.onBack ?? vi.fn()}
      onConnectBitbucket={vi.fn()}
    />,
  );

describe("TaskView", () => {
  it("shows the chats when one of them is to be shown", async () => {
    const view = (jump: number) => (
      <TaskView
        issue={issue}
        chatCount={0}
        boardError={null}
        jump={jump}
        onBack={vi.fn()}
        onConnectBitbucket={vi.fn()}
      />
    );
    const on = () => screen.getByRole("tab", { selected: true }).textContent;
    const { rerender } = render(view(1));
    expect(on()).toBe("Chats");
    fireEvent.click(screen.getByRole("tab", { name: "Description" }));
    rerender(view(1));
    expect(on()).toBe("Description");
    rerender(view(2));
    expect(on()).toBe("Chats");
    expect(await screen.findByText("+ New chat")).toBeTruthy();
  });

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

  it("marks the Pipeline tab when it needs the user, without opening it", async () => {
    const waits = (key: string, state: string) => ({
      issue: { ...issue, key },
      state,
    });
    api.pipelines.mockResolvedValue([
      waits("A-2", "needs_you"),
      waits("A-1", "working"),
    ]);
    let changed = (_: string) => {};
    api.onPipelineChanged.mockImplementation(async (cb) => {
      changed = cb;
      return () => {};
    });
    show({});
    const tabs = screen.getAllByRole("tab").map((t) => t.textContent);
    expect(tabs.slice(0, 3)).toEqual(["Description", "Analysis", "Pipeline"]);
    await waitFor(() => expect(api.pipelines).toHaveBeenCalled());
    expect(screen.queryByRole("img", { name: "needs you" })).toBeNull();
    api.pipelines.mockResolvedValue([waits("A-1", "needs_you")]);
    changed("A-1");
    expect(await screen.findByRole("img", { name: "needs you" })).toBeTruthy();
    expect(api.getPipeline).not.toHaveBeenCalled();

    api.getPipeline.mockResolvedValue({ run: null, can_start: "Not yet" });
    fireEvent.click(screen.getByRole("tab", { name: /Pipeline/ }));
    expect(await screen.findByText("Not yet")).toBeTruthy();
  });

  it("switches to Chats", async () => {
    show({});
    fireEvent.click(screen.getByRole("tab", { name: /Chats/ }));
    await waitFor(() => expect(api.listChats).toHaveBeenCalledWith("A-1"));
  });

  it("shows the number of chats", () => {
    show({ chatCount: 3 });
    expect(screen.getByRole("tab", { name: /Chats/ }).textContent).toContain(
      "3",
    );
  });

  it("Escape goes back", () => {
    const onBack = vi.fn();
    show({ onBack });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("Escape on the Chats tab stays in the task", async () => {
    const onBack = vi.fn();
    show({ onBack });
    fireEvent.click(screen.getByRole("tab", { name: /Chats/ }));
    await screen.findByRole("button", { name: "+ New chat" });
    fireEvent.keyDown(document.body, { key: "Escape" });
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

  it("goes from a chat to a file, and with its comments to a chat", async () => {
    const changed = (path: string) => ({
      path,
      old_path: null,
      status: "modified",
      added: 1,
      removed: 0,
      binary: false,
      stamp: "1",
    });
    api.listTaskRepos.mockResolvedValue([
      { dir: "api", path: "/wt/A-1/api", repo: "/src/api" },
    ]);
    api.getChanges.mockResolvedValue({
      branch: "A-1",
      base: "master",
      bases: ["master"],
      forked: true,
      commits: [],
      from: "f",
      to: null,
      files: [changed("a.txt"), changed("b.txt")],
      cut: false,
    });
    api.getFileDiff.mockResolvedValue({
      diff: {
        hunks: [{ old_start: 1, new_start: 1, lines: ["+hello"] }],
        cut: false,
      },
      binary: false,
    });
    const row = {
      id: "c1",
      title: "First",
      last_activity: null,
      user_messages: 1,
      state: "not_running",
    };
    api.listChats.mockResolvedValue([row]);
    show({});
    fireEvent.click(screen.getByRole("tab", { name: /Chats/ }));
    fireEvent.click(await screen.findByText("First"));
    fireEvent.click(await screen.findByText("Open in Diff"));
    expect(await screen.findByRole("region", { name: "b.txt" })).toBeTruthy();

    const diffTab = () => screen.getByRole("tab", { name: /Diff/ });
    expect(diffTab().textContent).toBe("Diff");
    fireEvent.mouseDown(document.querySelector(".diff-num") as Element);
    fireEvent.mouseUp(window);
    const editor = screen.getByRole("textbox", { name: "Comment" });
    fireEvent.change(editor, { target: { value: "Hi?" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(diffTab().textContent).toBe("Diff1");

    api.newChat.mockResolvedValue("c2");
    api.sendChatMessage.mockResolvedValue(undefined);
    api.listChats.mockResolvedValue([row, { ...row, id: "c2", title: null }]);
    fireEvent.click(screen.getByRole("button", { name: /Send to chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: "+ New chat" }));
    expect(await screen.findByText("chat c2")).toBeTruthy();
    expect(diffTab().textContent).toBe("Diff");
  });
});
