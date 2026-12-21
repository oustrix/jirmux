import { describe, expect, it } from "vitest";
import { buildPlan, localDay, sprintEnd } from "./planning";
import { at, done, issue, mockup, monday, sprint } from "./planning.fixture";

describe("sprintEnd", () => {
  it("moves an end before noon to the day before", () => {
    expect(sprintEnd("2026-12-26T10:00:00.000+03:00")).toBe("2026-12-25");
    expect(sprintEnd("2026-12-26T00:00:00.000+03:00")).toBe("2026-12-25");
  });
  it("keeps an end in the afternoon", () => {
    expect(sprintEnd("2026-12-25T18:00:00.000+03:00")).toBe("2026-12-25");
  });
});

describe("localDay", () => {
  it("reads Jira offsets without a colon and bare dates", () => {
    expect(localDay("2026-12-17T12:00:00.000+0300")).toBe("2026-12-17");
    expect(localDay("2026-12-17")).toBe("2026-12-17");
  });
});

describe("buildPlan on the mockup's sprint", () => {
  const m = buildPlan(mockup, monday);
  if (!m) throw new Error("no plan");

  it("counts working days around weekends and days off", () => {
    expect(m.start).toBe("2026-12-14");
    expect(m.end).toBe("2026-12-25");
    expect(m.workingTotal).toBe(8);
    expect(m.workingElapsed).toBe(5);
    expect(m.workingLeft).toBe(3);
    expect(m.offDays).toBe(2);
    expect(m.days).toHaveLength(12);
    expect(m.days.filter((d) => !d.working).map((d) => d.day)).toEqual([
      "2026-12-19",
      "2026-12-20",
      "2026-12-24",
      "2026-12-25",
    ]);
    expect(m.days.find((d) => d.day === "2026-12-24")?.offLabel).toBe(
      "Vacation",
    );
  });

  it("compares done against the plan for today", () => {
    expect(m.unit).toBe("SP");
    expect(m.scope).toBe(24);
    expect(m.done).toBe(11);
    expect(m.addedMidSprint).toBe(3);
    expect(m.doneTasks).toBe(3);
    expect(m.totalTasks).toBe(8);
    expect(m.noPointsCount).toBe(1);
    expect(m.planToday).toBe(15);
    expect(m.verdict).toEqual({ kind: "behind", by: 4 });
  });

  it("gives pace and forecast in working days", () => {
    expect(m.pace).toBeCloseTo(2.2);
    expect(m.neededPace).toBeCloseTo(13 / 3);
    expect(m.forecast).toBe("2026-12-30");
  });

  it("draws done, scope and plan per day", () => {
    const day = (d: string) => m.days.find((x) => x.day === d);
    expect(day("2026-12-14")).toMatchObject({ done: 0, scope: 21, plan: 3 });
    expect(day("2026-12-17")).toMatchObject({ done: 6, scope: 24 });
    expect(day("2026-12-20")).toMatchObject({ done: 11, plan: 15 });
    expect(day("2026-12-25")?.plan).toBe(24);
  });

  it("lists what is left by priority with flags", () => {
    expect(m.remaining.map((r) => r.issue.key)).toEqual([
      "A-110",
      "A-111",
      "A-112",
      "A-114",
      "A-113",
    ]);
    const row = (k: string) => m.remaining.find((r) => r.issue.key === k);
    expect(row("A-111")).toMatchObject({
      added: "2026-12-17",
      notStarted: true,
    });
    expect(row("A-110")).toMatchObject({ added: null, notStarted: false });
    expect(row("A-114")?.noPoints).toBe(true);
    expect(m.daysOffInSprint).toEqual(mockup.days_off);
  });
});

describe("buildPlan edge cases", () => {
  it("has no plan without an end date", () => {
    const m = buildPlan(
      { ...mockup, sprint: { ...sprint, end_date: null } },
      monday,
    );
    expect(m?.end).toBeNull();
    expect(m?.planToday).toBeNull();
    expect(m?.verdict).toBeNull();
    expect(m?.neededPace).toBeNull();
    expect(m?.forecast).toBeNull();
    expect(m?.workingTotal).toBeNull();
    expect(m?.days[m.days.length - 1]?.day).toBe("2026-12-21");
    expect(m?.days.every((d) => d.plan === null)).toBe(true);
  });

  it("is null without a sprint or its start", () => {
    expect(buildPlan({ ...mockup, sprint: null }, monday)).toBeNull();
    expect(
      buildPlan({ ...mockup, sprint: { ...sprint, start_date: null } }, monday),
    ).toBeNull();
  });

  it("counts only finished working days on a weekend", () => {
    const m = buildPlan(mockup, at(2026, 12, 19));
    expect(m?.workingElapsed).toBe(5);
    expect(m?.workingLeft).toBe(3);
    expect(m?.planToday).toBe(15);
  });

  it("plans the whole scope after the sprint's end", () => {
    const m = buildPlan(mockup, at(2026, 12, 29));
    expect(m?.workingElapsed).toBe(8);
    expect(m?.workingLeft).toBe(0);
    expect(m?.planToday).toBe(24);
    expect(m?.neededPace).toBeNull();
    expect(m?.verdict).toEqual({ kind: "behind", by: 13 });
  });

  it("counts tasks when nothing has story points", () => {
    const m = buildPlan(
      {
        ...mockup,
        issues: mockup.issues.map((i) => ({ ...i, story_points: null })),
      },
      monday,
    );
    expect(m?.unit).toBe("tasks");
    expect(m?.scope).toBe(8);
    expect(m?.done).toBe(3);
    expect(m?.noPointsCount).toBe(0);
    expect(m?.remaining.some((r) => r.noPoints)).toBe(false);
  });

  it("takes a reopened issue out of done from the reopening day", () => {
    const reopened = issue("R-1", {
      story_points: 2,
      status: "In Progress",
      status_category: "indeterminate",
      status_changes: [
        { at: "2026-12-15T12:00:00.000+0300", to: "Done" },
        { at: "2026-12-17T12:00:00.000+0300", to: "In Progress" },
      ],
    });
    const m = buildPlan(
      { ...mockup, issues: [...mockup.issues, reopened] },
      monday,
    );
    const day = (d: string) => m?.days.find((x) => x.day === d);
    expect(day("2026-12-16")?.done).toBe(5);
    expect(day("2026-12-17")?.done).toBe(6);
  });

  it("treats a carry-over on the first day as initial scope", () => {
    const carried = issue("C-1", {
      sprint_changes: [
        { at: "2026-12-14T15:00:00.000+0300", sprint_ids: [11, 12] },
      ],
    });
    const created = issue("C-2", { created: "2026-12-17T12:00:00.000+0300" });
    const m = buildPlan(
      { ...mockup, issues: [...mockup.issues, carried, created] },
      monday,
    );
    const row = (k: string) => m?.remaining.find((r) => r.issue.key === k);
    expect(row("C-1")?.added).toBeNull();
    expect(row("C-2")?.added).toBe("2026-12-17");
    expect(m?.addedMidSprint).toBe(4);
  });

  it("is on track within one point and ahead above", () => {
    const ahead = (extra: number) =>
      buildPlan(
        {
          ...mockup,
          issues: [
            ...mockup.issues,
            issue("X-1", { story_points: extra, ...done("2026-12-16") }),
          ],
        },
        monday,
      )?.verdict;
    // +e done and +e scope: done − plan = 0.375·e − 4.
    expect(ahead(8)).toEqual({ kind: "behind", by: 1 });
    expect(ahead(11)).toEqual({ kind: "on_track", by: 0 });
    expect(ahead(14)).toEqual({ kind: "ahead", by: 1.3 });
  });

  it("orders Jira Server priorities and flags Blocker and Critical", () => {
    const keys = ["Trivial", "Major", "Blocker", "Minor", "Critical", "High"];
    const m = buildPlan(
      {
        ...mockup,
        issues: keys.map((priority) => issue(priority, { priority })),
      },
      monday,
    );
    expect(m?.remaining.map((r) => r.issue.key)).toEqual([
      "Blocker",
      "Critical",
      "High",
      "Major",
      "Minor",
      "Trivial",
    ]);
    expect(
      m?.remaining.filter((r) => r.notStarted).map((r) => r.issue.key),
    ).toEqual(["Blocker", "Critical", "High"]);
  });

  it("keeps the previous state on a status no issue holds now", () => {
    const closed = issue("Z-1", {
      story_points: 2,
      status: "Closed",
      status_category: "done",
      status_changes: [
        { at: "2026-12-15T12:00:00.000+0300", to: "Done" },
        { at: "2026-12-16T12:00:00.000+0300", to: "Resolved" },
        { at: "2026-12-17T12:00:00.000+0300", to: "Closed" },
      ],
    });
    const m = buildPlan(
      { ...mockup, issues: [...mockup.issues, closed] },
      monday,
    );
    const day = (d: string) => m?.days.find((x) => x.day === d);
    // Done on the 15th, still done in the unknown "Resolved", done when Closed.
    expect(day("2026-12-15")?.done).toBe(5);
    expect(day("2026-12-16")?.done).toBe(5);
    expect(day("2026-12-21")?.done).toBe(m?.done);
  });

  it("ends a cut-short history in the current status", () => {
    // The changelog lost the move to Done: the last known change is In Progress.
    const cut = issue("T-1", {
      story_points: 2,
      ...done("2026-12-16"),
      status_changes: [
        { at: "2026-12-16T12:00:00.000+0300", to: "In Progress" },
      ],
    });
    const m = buildPlan({ ...mockup, issues: [...mockup.issues, cut] }, monday);
    expect(m?.done).toBe(13);
    expect(m?.days.find((x) => x.day === "2026-12-21")?.done).toBe(13);
  });

  it("caps the forecast when days off run for years", () => {
    const m = buildPlan(
      {
        ...mockup,
        days_off: [{ from: "2026-12-22", to: "9999-12-31", label: "" }],
      },
      monday,
    );
    expect(m?.forecast).toBeNull();
  });

  it("has no days before a sprint without an end starts", () => {
    const m = buildPlan(
      { ...mockup, sprint: { ...sprint, end_date: null } },
      at(2026, 12, 10),
    );
    expect(m?.days).toEqual([]);
  });

  it("forecasts exactly when the pace divides the rest", () => {
    // 5 working days, 7 SP done, 21 SP left: 15 working days, not 16.
    // 21 / (7 / 5) is 15.000000000000002 in floating point.
    const m = buildPlan(
      {
        ...mockup,
        days_off: [],
        issues: [
          issue("D-1", { story_points: 7, ...done("2026-12-15") }),
          issue("L-1", { story_points: 21 }),
        ],
      },
      monday,
    );
    // From Mon Dec 21: 15 working days end on Fri Jan 8.
    expect(m?.forecast).toBe("2027-01-08");
  });

  it("is not done while unestimated tasks are open", () => {
    const m = buildPlan(
      {
        ...mockup,
        issues: [
          issue("D-1", { story_points: 3, ...done("2026-12-15") }),
          issue("N-1", { story_points: null }),
        ],
      },
      monday,
    );
    expect(m?.forecast).toBeNull();
    expect(m?.remaining).toHaveLength(1);
  });

  it("counts pace over every working day once the sprint overruns", () => {
    // Sprint ended Fri Dec 25 (8 working days with the vacation); on
    // Mon Jan 4 five more working days have passed: 11 SP over 13 days.
    const m = buildPlan(mockup, at(2027, 1, 4));
    expect(m?.workingElapsed).toBe(8);
    expect(m?.pace).toBeCloseTo(11 / 13);
  });

  it("has no plan when days off cover the whole sprint", () => {
    const m = buildPlan(
      {
        ...mockup,
        days_off: [{ from: "2026-12-14", to: "2026-12-25", label: "" }],
      },
      monday,
    );
    expect(m?.workingTotal).toBe(0);
    expect(m?.planToday).toBeNull();
    expect(m?.verdict).toBeNull();
  });

  it("says done when nothing is left", () => {
    const m = buildPlan(
      {
        ...mockup,
        issues: [issue("D-1", { story_points: 3, ...done("2026-12-15") })],
      },
      monday,
    );
    expect(m?.forecast).toBe("done");
    expect(m?.remaining).toEqual([]);
  });
});
