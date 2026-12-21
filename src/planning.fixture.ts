import type { PlanIssue, Planning } from "./api";

/** The Planning mockup's sprint, shared by the planning tests. */
export const sprint = {
  id: 12,
  name: "S12",
  state: "ACTIVE",
  start_date: "2026-12-14T10:00:00.000+03:00",
  end_date: "2026-12-26T10:00:00.000+03:00",
};

export function issue(key: string, o: Partial<PlanIssue> = {}): PlanIssue {
  return {
    key,
    summary: `summary ${key}`,
    status: "To Do",
    status_category: "new",
    issue_type: "Story",
    priority: "Medium",
    created: "2026-12-10T12:00:00.000+0300",
    story_points: 1,
    status_changes: [],
    sprint_changes: [],
    ...o,
  };
}

export const done = (day: string) => ({
  status: "Done",
  status_category: "done",
  status_changes: [{ at: `${day}T12:00:00.000+0300`, to: "Done" }],
});

// The mockup: 24 SP, 3 SP added on Dec 17, 11 SP done, vacation Dec 24–25.
export const mockup: Planning = {
  sprint,
  days_off: [{ from: "2026-12-24", to: "2026-12-25", label: "Vacation" }],
  issues: [
    issue("A-110", {
      priority: "High",
      story_points: 5,
      status: "In Progress",
      status_category: "indeterminate",
      status_changes: [
        { at: "2026-12-15T12:00:00.000+0300", to: "In Progress" },
      ],
    }),
    issue("A-101", { story_points: 3, ...done("2026-12-15") }),
    issue("A-113", { priority: "Low", story_points: 2 }),
    issue("A-111", {
      priority: "High",
      story_points: 3,
      sprint_changes: [
        { at: "2026-12-17T12:00:00.000+0300", sprint_ids: [12] },
      ],
    }),
    issue("A-102", { story_points: 3, ...done("2026-12-17") }),
    issue("A-112", {
      story_points: 3,
      status: "Review",
      status_category: "indeterminate",
    }),
    issue("A-114", { story_points: null }),
    issue("A-103", { story_points: 5, ...done("2026-12-18") }),
  ],
};

export const at = (y: number, m: number, d: number) =>
  new Date(y, m - 1, d, 12);
export const monday = at(2026, 12, 21);
