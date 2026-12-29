import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActiveChat, AnalysisSummary, ChatState, Issue } from "../api";
import { pipeline } from "../chat.fixture";
import { taskLine } from "../pipeline";
import TaskCard from "./TaskCard";

afterEach(cleanup);

const issue = {
  key: "A-1",
  summary: "s",
  issue_type: "Task",
  priority: null,
} as unknown as Issue;

function card(analysis?: AnalysisSummary) {
  return render(
    <TaskCard
      issue={issue}
      count={0}
      latest={null}
      analysis={analysis}
      onSelect={vi.fn()}
    />,
  ).container.querySelector(".analysis-dot");
}

describe("TaskCard analysis dot", () => {
  it("card_shows_outdated_dot_title", () => {
    const dot = card({ status: "done", outdated: true, has_result: true });
    expect(dot?.classList.contains("outdated")).toBe(true);
    expect(dot?.getAttribute("title")).toBe("Analysis outdated");
    expect(dot?.textContent).toBe("");
  });

  it("maps statuses", () => {
    const s = (status: AnalysisSummary["status"], has_result = false) =>
      card({ status, outdated: false, has_result });
    expect(s("queued")?.getAttribute("title")).toBe("Analysis queued");
    expect(s("running")?.getAttribute("title")).toBe("Analysing…");
    expect(s("done", true)?.getAttribute("title")).toBe("Analysed");
    expect(s("failed")?.getAttribute("title")).toBe("Analysis failed");
    expect(s("cancelled")).toBeNull();
    expect(s("cancelled", true)?.classList.contains("done")).toBe(true);
    expect(card()).toBeNull();
  });
});

describe("TaskCard kind", () => {
  const show = (over: Partial<Issue>) =>
    render(
      <TaskCard
        issue={{ ...issue, ...over }}
        count={0}
        latest={null}
        onSelect={vi.fn()}
      />,
    ).container;

  it("is labelled and coloured by kind", () => {
    const c = show({ issue_type: "Change task", priority: "High" });
    expect(c.querySelector(".card.kind-dev")).not.toBeNull();
    expect(c.querySelector(".kind-label")?.textContent).toBe("Dev");
    expect(c.querySelector(".card-meta")?.textContent).toBe("High");
  });

  it("names the Jira type of other kinds and skips an empty meta row", () => {
    const c = show({ issue_type: "Story" });
    expect(c.querySelector(".card.kind-other")).not.toBeNull();
    expect(c.querySelector(".kind-label")?.textContent).toBe("Story");
    expect(c.querySelector(".card-meta")).toBeNull();
  });
});

it("shows what the most urgent chat does instead of the count", () => {
  const { container } = render(
    <TaskCard
      issue={issue}
      count={2}
      latest={null}
      state="needs_you"
      line="needs you: permission"
      onSelect={vi.fn()}
    />,
  );
  expect(container.querySelector(".card-chat.needs_you")?.textContent).toBe(
    "needs you: permission",
  );
  expect(container.querySelector(".badge")).toBeNull();
});

it("counts chats", () => {
  const badge = (count: number) =>
    render(
      <TaskCard issue={issue} count={count} latest={null} onSelect={vi.fn()} />,
    ).container.querySelector(".badge")?.textContent;
  expect(badge(1)).toBe("1 chat");
  expect(badge(2)).toBe("2 chats");
});

describe("a task with a pipeline", () => {
  const line = (state: ChatState, label: string, chatState?: ChatState) => {
    const asks = chatState === "needs_you" ? "permission" : null;
    const chat = chatState && ({ issue, state: chatState, asks } as ActiveChat);
    const does = taskLine(chat, pipeline("A-1", { state, label }));
    const c = render(
      <TaskCard
        issue={issue}
        count={2}
        latest={null}
        state={does?.state}
        line={does?.line}
        onSelect={vi.fn()}
      />,
    ).container;
    expect(c.querySelector(".badge")).toBeNull();
    const row = c.querySelector(".card-chat");
    return [row?.className, row?.textContent];
  };

  it("tells what the pipeline does, not the chat", () => {
    expect(line("working", "pipeline: code", "finished")).toEqual([
      "card-chat working",
      "pipeline: code",
    ]);
    expect(line("finished", "ready")).toEqual(["card-chat finished", "ready"]);
  });

  it("tells about a chat that needs the user when the pipeline does not", () => {
    expect(line("working", "pipeline: code", "needs_you")).toEqual([
      "card-chat needs_you",
      "needs you: permission",
    ]);
  });

  it("tells about any active chat when the pipeline stands", () => {
    for (const [state, told] of [
      ["needs_you", "needs you: permission"],
      ["failed", "failed"],
      ["finished", "finished"],
      ["working", "working"],
    ] as const)
      expect(line("not_running", "paused", state)).toEqual([
        `card-chat ${state}`,
        told,
      ]);
    expect(line("not_running", "paused")).toEqual([
      "card-chat not_running",
      "paused",
    ]);
    for (const state of ["failed", "finished", "working"] as const)
      expect(line("needs_you", "question", state)).toEqual([
        "card-chat needs_you",
        "needs you: question",
      ]);
  });

  it("tells about the pipeline when both need the user", () => {
    expect(line("needs_you", "approve the solution", "needs_you")).toEqual([
      "card-chat needs_you",
      "needs you: approve the solution",
    ]);
  });
});

describe("To factory", () => {
  const show = (onHandOver?: (i: Issue) => Promise<void>) => {
    const onSelect = vi.fn();
    render(
      <TaskCard
        issue={issue}
        count={0}
        latest={null}
        onSelect={onSelect}
        onHandOver={onHandOver}
      />,
    );
    return onSelect;
  };
  const button = () =>
    screen.queryByRole<HTMLButtonElement>("button", { name: "To factory" });

  it("hands the task over, once, and does not open it", async () => {
    let done = () => {};
    const handOver = vi.fn(
      () =>
        new Promise<void>((r) => {
          done = r;
        }),
    );
    const onSelect = show(handOver);
    fireEvent.click(button() as Element);
    fireEvent.click(button() as Element);
    expect(handOver.mock.calls).toEqual([[issue]]);
    expect(button()?.disabled).toBe(true);
    await act(async () => done());
    expect(button()?.disabled).toBe(false);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("is beside the button that opens the task", () => {
    const onSelect = show(vi.fn());
    fireEvent.click(screen.getByRole("button", { name: "A-1 s" }));
    expect(onSelect).toHaveBeenCalledWith(issue);
  });

  it("is not there when the task cannot be handed over", () => {
    show();
    expect(button()).toBeNull();
  });
});
