import { describe, expect, it } from "vitest";
import type { Issue, TaskKind } from "./api";
import { groupByKind, kindLabel } from "./taskKind";

const mk = (kind: TaskKind, issue_type = "", key = "A-1") =>
  ({ key, kind, issue_type }) as Issue;

it("labels other kinds with the Jira type", () => {
  expect(kindLabel(mk("dev", "Change task"))).toBe("Dev");
  expect(kindLabel(mk("other", "Story"))).toBe("Story");
  expect(kindLabel(mk("other"))).toBe("Other");
});

describe("groupByKind", () => {
  it("orders the kinds and keeps the issues' order within one", () => {
    const groups = groupByKind([
      mk("other", "", "A-1"),
      mk("analytics", "", "A-2"),
      mk("dev", "", "A-3"),
      mk("other", "", "A-4"),
      mk("dev", "", "A-5"),
    ]);
    expect(groups.map((g) => [g.kind, g.issues.map((i) => i.key)])).toEqual([
      ["dev", ["A-3", "A-5"]],
      ["analytics", ["A-2"]],
      ["other", ["A-1", "A-4"]],
    ]);
    expect(groupByKind([])).toEqual([]);
  });
});
