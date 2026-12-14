import { describe, expect, it } from "vitest";
import { toColumns } from "./board";
import type { Issue } from "./api";

const mk = (key: string, status: string, status_category: string): Issue => ({
  key,
  summary: key,
  status,
  status_category,
  issue_type: "Task",
  priority: null,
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
