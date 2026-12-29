import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  AnalysisSummary,
  Board as BoardData,
  Issue,
  PipelineSummary,
} from "../api";
import { pipeline } from "../chat.fixture";
import { forgetKept, keep } from "../useKept";
import { begun } from "./ApprovalCard";
import Board from "./Board";
import { solutionCard } from "./PipelinePanel";

// A card calls it each time it is drawn; calls inside the module are not
// counted.
const drawn = vi.hoisted(() => vi.fn());
vi.mock("../taskKind", async (original) => {
  const real = await original<typeof import("../taskKind")>();
  return {
    ...real,
    kindLabel: (i: Issue) => {
      drawn(i.key);
      return real.kindLabel(i);
    },
  };
});

const api = vi.hoisted(() => ({ handOver: vi.fn() }));
vi.mock("../api", () => api);
vi.mock("./TopBar", () => ({
  default: ({ error }: { error: string | null }) => <header>{error}</header>,
}));
afterEach(() => {
  cleanup();
  localStorage.clear();
  forgetKept();
  vi.clearAllMocks();
});

const mk = (
  key: string,
  kind: Issue["kind"],
  status = "In Progress",
): Issue => ({
  key,
  summary: key,
  status,
  status_category: "indeterminate",
  issue_type: "Task",
  kind,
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
      mk("A-1", "analytics"),
      mk("A-2", "dev"),
      mk("A-3", "other"),
      mk("A-4", "dev"),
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
      mk("A-1", "dev"),
      mk("A-2", "dev", "Closed"),
      mk("A-3", "analytics", "Closed"),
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
  const closed = mk("A-2", "dev", "Closed");
  const { unmount } = render(view([closed]));
  fireEvent.click(header("Closed"));
  unmount();

  const { rerender } = render(view([mk("A-1", "dev")]));
  fireEvent.click(header("In Progress"));
  rerender(view([closed]));
  expect(expanded("Closed")).toBe("false");
});

it("lists tasks with a live chat that are not on the board", () => {
  const onSelect = vi.fn();
  const issue = mk("A-9", "other");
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
          issues: [mk("A-1", "other")],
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
    "factory: code",
  );
});

it("draws again only the cards whose pipeline line changed", () => {
  const data = {
    issues: [mk("A-1", "other"), mk("A-2", "other")],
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
    <Board {...same} pipelines={pipelines("factory: code")} />,
  );
  drawn.mockClear();
  rerender(<Board {...same} pipelines={pipelines("factory: code")} />);
  expect(drawn).not.toHaveBeenCalled();
  rerender(<Board {...same} pipelines={pipelines("silent")} />);
  expect([...new Set(drawn.mock.calls.flat())]).toEqual(["A-1"]);
});

describe("To factory", () => {
  const analysed: AnalysisSummary = {
    status: "done",
    outdated: false,
    has_result: true,
  };
  const show = (
    over: Partial<Issue> = {},
    summary?: Partial<PipelineSummary>,
    analysis: AnalysisSummary | null = analysed,
  ) => {
    const issue = { ...mk("A-1", "other"), ...over };
    render(
      <Board
        board={{ issues: [issue], status_order: [] } as unknown as BoardData}
        error={null}
        summaries={{}}
        analyses={analysis ? { "A-1": analysis } : {}}
        lastOk={null}
        onSelect={vi.fn()}
        updater={{} as never}
        onView={vi.fn()}
        chats={new Map()}
        pipelines={new Map(summary && [["A-1", pipeline("A-1", summary)]])}
        offBoard={[]}
      />,
    );
    return issue;
  };
  const button = () => screen.queryByRole("button", { name: "To factory" });

  it("is there for an analysed task and for a pipeline that can take it", () => {
    show();
    expect(button()).not.toBeNull();
    cleanup();
    show({}, { can_hand_over: true }, null);
    expect(button()).not.toBeNull();
  });

  it("is not there otherwise", () => {
    show({}, undefined, null);
    expect(button()).toBeNull();
    cleanup();
    show({}, undefined, { ...analysed, status: "running", has_result: false });
    expect(button()).toBeNull();
    cleanup();
    // Handed over or approved, also when it has ended and was looked at.
    show({}, { can_hand_over: false, state: "finished", shown: false });
    expect(button()).toBeNull();
    cleanup();
    show({ status_category: "done" });
    expect(button()).toBeNull();
    cleanup();
    // The board knows it before the pipeline does.
    show({ status_category: "done" }, { can_hand_over: true });
    expect(button()).toBeNull();
  });

  it("tells what went wrong until the next click", async () => {
    api.handOver.mockRejectedValueOnce({ code: "error", message: "Not now" });
    const issue = show();
    fireEvent.click(button() as Element);
    expect(api.handOver).toHaveBeenCalledWith(issue, false);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "A-1: Not now",
    );
    api.handOver.mockResolvedValueOnce(undefined);
    fireEvent.click(button() as Element);
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("does not pass over an answer the user has begun", async () => {
    const options = { version: 2, picks: [{ decision: 1, option: 2 }] };
    const draft = { picks: {}, options, writing: false, text: "" };
    act(() => keep(solutionCard("A-1"), draft));
    show({}, { can_hand_over: true, solution_version: 2 });
    fireEvent.click(button() as Element);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "You have begun to answer what its agent proposes",
    );
    expect(api.handOver).not.toHaveBeenCalled();
    cleanup();
    // A branch to start from, too.
    const base = { ...draft, options: null, picks: { "base/api": "release" } };
    act(() => keep(solutionCard("A-1"), base));
    show({}, { can_hand_over: true, solution_version: 2 });
    fireEvent.click(button() as Element);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "You have chosen where its worktrees come from",
    );
    expect(api.handOver).not.toHaveBeenCalled();
    cleanup();
    act(() => keep(solutionCard("A-1"), draft));
    // Nor of an older solution: the card tells that they are not taken over.
    show({}, { can_hand_over: true, solution_version: 3 });
    fireEvent.click(button() as Element);
    await screen.findByRole("alert");
    expect(api.handOver).not.toHaveBeenCalled();
    cleanup();
    // A reply half written, until it is cancelled.
    const reply = { ...draft, options: null, writing: true, text: "Shorter" };
    act(() => keep(solutionCard("A-1"), reply));
    show({}, { can_hand_over: true, solution_version: 2 });
    fireEvent.click(button() as Element);
    await screen.findByRole("alert");
    expect(api.handOver).not.toHaveBeenCalled();
    cleanup();
    act(() => keep(solutionCard("A-1"), { ...reply, writing: false }));
    show({}, { can_hand_over: true, solution_version: 2 });
    fireEvent.click(button() as Element);
    await waitFor(() => expect(api.handOver).toHaveBeenCalledOnce());
    cleanup();
    api.handOver.mockClear();
    act(() => keep(solutionCard("A-1"), draft));
    // Without a solution there is no card to answer: they are of a closed run.
    show({}, { can_hand_over: true, solution_version: 0 });
    fireEvent.click(button() as Element);
    await waitFor(() => expect(api.handOver).toHaveBeenCalledOnce());
    cleanup();
    api.handOver.mockClear();
    act(() => keep(solutionCard("A-1"), draft));
    // Of steps that are not for the task any more: they go, with the card.
    const gone = { solution_version: 2, other_kind: true };
    show({}, { can_hand_over: true, ...gone });
    fireEvent.click(button() as Element);
    await waitFor(() => expect(begun(solutionCard("A-1"))).toBeNull());
    expect(api.handOver).toHaveBeenCalledOnce();
  });
});
