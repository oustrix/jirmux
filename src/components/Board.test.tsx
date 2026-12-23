import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Board as BoardData, Issue } from "../api";
import { pipeline } from "../chat.fixture";
import Board from "./Board";

// A card calls it each time it is drawn; calls inside the module are not
// counted.
const drawn = vi.hoisted(() => vi.fn());
vi.mock("../taskKind", async (original) => {
  const real = await original<typeof import("../taskKind")>();
  return {
    ...real,
    taskKind: (i: Issue) => {
      drawn(i.key);
      return real.taskKind(i);
    },
  };
});

vi.mock("./TopBar", () => ({ default: () => null }));
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const mk = (
  key: string,
  issue_type: string,
  status = "In Progress",
): Issue => ({
  key,
  summary: key,
  status,
  status_category: "indeterminate",
  issue_type,
  priority: null,
  updated: "",
  sprints: [],
});

const view = (issues: Issue[]) => (
  <Board
    board={{ issues, status_order: [] } as unknown as BoardData}
    error={null}
    summaries={{}}
    analyses={{}}
    lastOk={null}
    onSelect={vi.fn()}
    updater={{} as never}
    onView={vi.fn()}
    chats={new Map()}
    pipelines={new Map()}
    offBoard={[]}
  />
);

it("splits a column into groups by kind", () => {
  const { container } = render(
    view([
      mk("A-1", "Process task"),
      mk("A-2", "Change task"),
      mk("A-3", "Story"),
      mk("A-4", "Change task"),
    ]),
  );
  const texts = (sel: string) =>
    [...container.querySelectorAll(sel)].map((e) => e.textContent);
  expect(texts(".kind-heading")).toEqual(["Dev", "Analytics", "Other"]);
  expect(texts(".card-summary")).toEqual(["A-2", "A-4", "A-1", "A-3"]);
  expect(texts(".count")).toEqual(["4"]);
  expect(texts(".kind-count")).toEqual(["2", "1", "1"]);
  expect(
    [...container.querySelectorAll(".kind-count")].map((e) =>
      e.getAttribute("title"),
    ),
  ).toEqual(["Dev", "Analytics", "Other"]);
});

const header = (status: string) =>
  screen.getByRole("button", { name: new RegExp(`^${status}`) });
const expanded = (status: string) =>
  header(status).getAttribute("aria-expanded");

it("collapses a column to its header and expands it back", () => {
  render(
    view([
      mk("A-1", "Change task"),
      mk("A-2", "Change task", "Closed"),
      mk("A-3", "Process task", "Closed"),
    ]),
  );
  expect(expanded("Closed")).toBe("true");

  fireEvent.click(header("Closed"));
  expect(expanded("Closed")).toBe("false");
  expect(screen.queryByText("A-2", { selector: ".card-summary" })).toBeNull();
  expect(header("Closed").querySelector(".count")?.textContent).toBe("2");
  expect(header("Closed").querySelectorAll(".kind-count")).toHaveLength(2);
  expect(expanded("In Progress")).toBe("true");
  expect(screen.getByText("A-1", { selector: ".card-summary" })).toBeTruthy();

  fireEvent.click(header("Closed"));
  expect(expanded("Closed")).toBe("true");
  expect(screen.getByText("A-2", { selector: ".card-summary" })).toBeTruthy();
});

it("remembers a collapsed status across restarts and while it is absent", () => {
  const closed = mk("A-2", "Change task", "Closed");
  const { unmount } = render(view([closed]));
  fireEvent.click(header("Closed"));
  unmount();

  const { rerender } = render(view([mk("A-1", "Change task")]));
  fireEvent.click(header("In Progress"));
  rerender(view([closed]));
  expect(expanded("Closed")).toBe("false");
});

it("lists tasks with a live chat that are not on the board", () => {
  const onSelect = vi.fn();
  const issue = mk("A-9", "Story");
  render(
    <Board
      board={{ issues: [], status_order: [] } as unknown as BoardData}
      error={null}
      summaries={{}}
      analyses={{}}
      lastOk={null}
      onSelect={onSelect}
      updater={{} as never}
      onView={vi.fn()}
      chats={new Map()}
      pipelines={new Map()}
      offBoard={[{ issue, state: "needs_you", line: "needs you: question" }]}
    />,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "A-9 needs you: question" }),
  );
  expect(onSelect).toHaveBeenCalledWith(issue);
});

it("tells on a card what the pipeline of its task does", () => {
  const { container } = render(
    <Board
      board={
        {
          issues: [mk("A-1", "Story")],
          status_order: [],
        } as unknown as BoardData
      }
      error={null}
      summaries={{}}
      analyses={{}}
      lastOk={null}
      onSelect={vi.fn()}
      updater={{} as never}
      onView={vi.fn()}
      chats={new Map()}
      pipelines={new Map([["A-1", pipeline("A-1")]])}
      offBoard={[]}
    />,
  );
  expect(container.querySelector(".card-chat.working")?.textContent).toBe(
    "pipeline: code",
  );
});

it("draws again only the cards whose pipeline line changed", () => {
  const data = {
    issues: [mk("A-1", "Story"), mk("A-2", "Story")],
    status_order: [],
  } as unknown as BoardData;
  const same = {
    board: data,
    error: null,
    summaries: {},
    analyses: {},
    lastOk: null,
    onSelect: vi.fn(),
    updater: {} as never,
    onView: vi.fn(),
    chats: new Map(),
    offBoard: [],
  };
  const pipelines = (label: string) =>
    new Map([
      ["A-1", pipeline("A-1", { label })],
      ["A-2", pipeline("A-2")],
    ]);
  const { rerender } = render(
    <Board {...same} pipelines={pipelines("pipeline: code")} />,
  );
  drawn.mockClear();
  rerender(<Board {...same} pipelines={pipelines("pipeline: code")} />);
  expect(drawn).not.toHaveBeenCalled();
  rerender(<Board {...same} pipelines={pipelines("silent")} />);
  expect([...new Set(drawn.mock.calls.flat())]).toEqual(["A-1"]);
});
