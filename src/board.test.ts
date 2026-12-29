import { describe, expect, it } from "vitest";
import type { Issue } from "./api";
import { orderRank, toColumns } from "./board";

const mk = (key: string, status: string, status_category: string): Issue => ({
  key,
  summary: key,
  status,
  status_category,
  issue_type: "Task",
  kind: "other",
  priority: null,
  updated: "",
  sprints: [],
});

describe("toColumns", () => {
  it("orders by category then first appearance", () => {
    const cols = toColumns([
      mk("A-1", "Review", "indeterminate"),
      mk("A-2", "To Do", "new"),
      mk("A-3", "In Progress", "indeterminate"),
      mk("A-4", "Done", "done"),
      mk("A-5", "Review", "indeterminate"),
    ]);
    expect(cols.map((c) => c.status)).toEqual([
      "To Do",
      "Review",
      "In Progress",
      "Done",
    ]);
    expect(cols[1].issues.map((i) => i.key)).toEqual(["A-1", "A-5"]);
  });

  it("skips empty and puts unknown category last", () => {
    expect(toColumns([])).toEqual([]);
    const cols = toColumns([
      mk("A-1", "Weird", "mystery"),
      mk("A-2", "Done", "done"),
      mk("A-3", "To Do", "new"),
    ]);
    expect(cols.map((c) => c.status)).toEqual(["To Do", "Done", "Weird"]);
  });
});

describe("status order", () => {
  const order = ["backlog", "to do", "progress", "review", "test"];

  it("puts In Progress before Review whatever the rank", () => {
    const cols = toColumns(
      [
        mk("A-1", "Sprint Backlog", "new"),
        mk("A-2", "Review", "indeterminate"),
        mk("A-3", "In Progress", "indeterminate"),
      ],
      order,
    );
    expect(cols.map((c) => c.status)).toEqual([
      "Sprint Backlog",
      "In Progress",
      "Review",
    ]);
  });

  it("keeps categories first and unmatched statuses after matched ones", () => {
    const cols = toColumns(
      [
        mk("A-1", "Done", "done"),
        mk("A-2", "Blocked", "indeterminate"),
        mk("A-3", "Testing", "indeterminate"),
        mk("A-4", "In Progress", "indeterminate"),
      ],
      order,
    );
    expect(cols.map((c) => c.status)).toEqual([
      "In Progress",
      "Testing",
      "Blocked",
      "Done",
    ]);
  });

  it("prefers an exact name over a partial match", () => {
    expect(orderRank("Code Review", ["review", "code review"])).toBe(1);
    expect(orderRank("CODE REVIEW", ["review"])).toBe(0);
    expect(orderRank("Blocked", ["review"])).toBe(1);
  });
});
