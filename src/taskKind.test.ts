import { describe, expect, it } from "vitest";
import type { Issue } from "./api";
import { groupByKind, kindLabel, taskKind } from "./taskKind";

const mk = (issue_type: string, summary = "s", key = "A-1") =>
  ({ key, summary, issue_type }) as Issue;

describe("taskKind", () => {
  it("follows the issue type", () => {
    expect(taskKind(mk("Change task"))).toBe("dev");
    expect(taskKind(mk("Process task"))).toBe("analytics");
    expect(taskKind(mk("Bug"))).toBe("bug");
    expect(taskKind(mk("Task"))).toBe("other");
    expect(taskKind(mk(" CHANGE TASK "))).toBe("dev");
  });

  it("prefers the analytics tag over the type", () => {
    expect(taskKind(mk("Change task", "[Аналитика] (x)"))).toBe("analytics");
    expect(taskKind(mk("Task", "[Backend] [ analytics ] x"))).toBe("analytics");
    expect(taskKind(mk("Change task", "[Go] (Аналитика x)"))).toBe("dev");
  });

  it("labels other kinds with the Jira type", () => {
    expect(kindLabel(mk("Change task"))).toBe("Dev");
    expect(kindLabel(mk("Story"))).toBe("Story");
    expect(kindLabel(mk(""))).toBe("Other");
  });
});

describe("groupByKind", () => {
  it("orders the kinds and keeps the issues' order within one", () => {
    const groups = groupByKind([
      mk("Story", "s", "A-1"),
      mk("Process task", "s", "A-2"),
      mk("Change task", "s", "A-3"),
      mk("Task", "s", "A-4"),
      mk("Change task", "s", "A-5"),
    ]);
    expect(groups.map((g) => [g.kind, g.issues.map((i) => i.key)])).toEqual([
      ["dev", ["A-3", "A-5"]],
      ["analytics", ["A-2"]],
      ["other", ["A-1", "A-4"]],
    ]);
    expect(groupByKind([])).toEqual([]);
  });
});
