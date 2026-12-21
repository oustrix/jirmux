import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Board as BoardData, Issue } from "../api";
import Board from "./Board";

vi.mock("./TopBar", () => ({ default: () => null }));
afterEach(cleanup);

const mk = (key: string, issue_type: string): Issue => ({
  key,
  summary: key,
  status: "In Progress",
  status_category: "indeterminate",
  issue_type,
  priority: null,
  updated: "",
  sprints: [],
});

it("splits a column into groups by kind", () => {
  const board = {
    issues: [
      mk("A-1", "Process task"),
      mk("A-2", "Change task"),
      mk("A-3", "Story"),
      mk("A-4", "Change task"),
    ],
    status_order: [],
  } as unknown as BoardData;
  const { container } = render(
    <Board
      board={board}
      error={null}
      summaries={{}}
      analyses={{}}
      lastOk={null}
      onSelect={vi.fn()}
      updater={{} as never}
      onView={vi.fn()}
    />,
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
