import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { at, issue, mockup, monday, sprint } from "../planning.fixture";

const api = vi.hoisted(() => ({
  getPlanning: vi.fn(),
  addDayOff: vi.fn(),
  removeDayOff: vi.fn(),
}));
vi.mock("../api", () => api);

import PlanningView from "./PlanningView";

const updater = { state: { kind: "idle" } } as never;

function show(onSelect = vi.fn()) {
  render(
    <PlanningView
      active
      cache={{ current: null }}
      settingsError={null}
      updater={updater}
      onSelect={onSelect}
      onView={vi.fn()}
    />,
  );
  return onSelect;
}

describe("PlanningView", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(monday);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.clearAllMocks();
  });

  it("shows the verdict, pace and forecast", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    show();
    expect(await screen.findByText("Behind by 4 SP")).toBeTruthy();
    expect(screen.getByText("plan for today 15 SP, done 11 SP")).toBeTruthy();
    expect(screen.getByText("11 / 24 SP")).toBeTruthy();
    expect(
      screen.getByText("3 of 8 tasks · +3 SP added mid-sprint"),
    ).toBeTruthy();
    expect(screen.getByText("4.3 SP/day")).toBeTruthy();
    expect(screen.getByText("your pace so far 2.2 SP/day")).toBeTruthy();
    expect(screen.getByText("~Dec 30")).toBeTruthy();
    expect(
      screen.getByText("at current pace · sprint ends Dec 25"),
    ).toBeTruthy();
    expect(
      screen.getByText(
        "Dec 14 – Dec 25 · working day 6 of 8 · 2 days off · 3 working days left",
      ),
    ).toBeTruthy();
  });

  it("off screen asks nothing; back on screen counts from today", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    const view = (active: boolean) => (
      <PlanningView
        active={active}
        cache={{ current: mockup }}
        settingsError={null}
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />
    );
    const { rerender } = render(view(false));
    expect(api.getPlanning).not.toHaveBeenCalled();
    expect(screen.getByText(/working day 6 of 8/)).toBeTruthy();
    vi.setSystemTime(new Date(monday.getTime() + 24 * 3600 * 1000));
    api.getPlanning.mockReturnValue(new Promise(() => {}));
    rerender(view(true));
    expect(api.getPlanning).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/working day 7 of 8/)).toBeTruthy();
  });

  it("lists the remaining tasks by priority and opens one", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    const onSelect = show();
    await screen.findByText("Behind by 4 SP");
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows.map((r) => r.querySelector(".key")?.textContent)).toEqual([
      "A-110",
      "A-111",
      "A-112",
      "A-114",
      "A-113",
    ]);
    expect(rows[1].textContent).toContain("⚠ not started");
    expect(rows[1].textContent).toContain("added Dec 17");
    expect(rows[3].textContent).toContain("no SP");
    fireEvent.click(rows[1]);
    expect(onSelect).toHaveBeenCalledWith("A-111");
  });

  it("explains a sprint without an end date", async () => {
    api.getPlanning.mockResolvedValue({
      ...mockup,
      sprint: { ...sprint, end_date: null },
    });
    show();
    expect(await screen.findByText("Sprint has no end date")).toBeTruthy();
  });

  it("counts in tasks with singular labels", async () => {
    api.getPlanning.mockResolvedValue({
      ...mockup,
      issues: [
        issue("A-1", { story_points: null }),
        issue("A-2", { story_points: null }),
      ],
    });
    show();
    // 2 tasks, plan for today 2 × 5/8 = 1.25: behind by 1.3 tasks.
    expect(await screen.findByText("Behind by 1.3 tasks")).toBeTruthy();
    expect(screen.getByText("0 / 2 tasks")).toBeTruthy();
    expect(screen.getByText(/^2 tasks left/)).toBeTruthy();
  });

  it("uses the singular for one task", async () => {
    vi.setSystemTime(at(2026, 12, 29));
    api.getPlanning.mockResolvedValue({
      ...mockup,
      issues: [issue("A-1", { story_points: null })],
    });
    show();
    expect(await screen.findByText("Behind by 1 task")).toBeTruthy();
  });

  it("does not say working day 0 on a non-working first day", async () => {
    vi.setSystemTime(at(2026, 12, 19));
    api.getPlanning.mockResolvedValue({
      ...mockup,
      sprint: { ...sprint, start_date: "2026-12-19T10:00:00.000+03:00" },
    });
    show();
    const line = await screen.findByText(/^Dec 19 – Dec 25/);
    expect(line.textContent).not.toContain("working day 0");
  });

  it("shows no chart before a sprint without an end starts", async () => {
    vi.setSystemTime(at(2026, 12, 10));
    api.getPlanning.mockResolvedValue({
      ...mockup,
      sprint: { ...sprint, end_date: null },
    });
    show();
    expect(
      await screen.findByText("The sprint has not started yet."),
    ).toBeTruthy();
    expect(screen.queryByRole("img", { name: "Burn-up chart" })).toBeNull();
  });

  it("redraws after a day off without asking Jira again", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    api.removeDayOff.mockResolvedValue([]);
    show();
    await screen.findByText("Behind by 4 SP");
    fireEvent.click(screen.getByTitle("Remove"));
    // Without the vacation: 10 working days, plan for today 24 × 5/10 = 12.
    expect(await screen.findByText("Behind by 1 SP")).toBeTruthy();
    expect(api.getPlanning).toHaveBeenCalledTimes(1);
  });

  it("shows the cached answer at once and its sprint name", () => {
    api.getPlanning.mockReturnValue(new Promise(() => {}));
    render(
      <PlanningView
        active
        cache={{ current: mockup }}
        settingsError={null}
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />,
    );
    expect(screen.getByText("Behind by 4 SP")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "S12" })).toBeTruthy();
  });

  it("says when days off leave no working days", async () => {
    api.getPlanning.mockResolvedValue({
      ...mockup,
      days_off: [{ from: "2026-12-14", to: "2026-12-25", label: "" }],
    });
    show();
    expect(
      await screen.findByText("No working days in this sprint"),
    ).toBeTruthy();
    expect(screen.queryByText("Sprint has no end date")).toBeNull();
  });

  it("marks the plan and done gap at today on the chart", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    show();
    expect(await screen.findByText("−4 SP")).toBeTruthy();
  });

  it("keeps its panels apart from Jira's own .panel blocks", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    const { container } = render(
      <PlanningView
        active
        cache={{ current: null }}
        settingsError={null}
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />,
    );
    await screen.findAllByText("Behind by 4 SP");
    expect(container.querySelector(".panel")).toBeNull();
    expect(container.querySelector(".plan-panel")).toBeTruthy();
  });

  it("shows a Jira settings failure in its own header", async () => {
    api.getPlanning.mockResolvedValue(mockup);
    render(
      <PlanningView
        active
        cache={{ current: null }}
        settingsError="Jira settings not saved: HTTP 500"
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />,
    );
    expect(
      await screen.findByText("Jira settings not saved: HTTP 500"),
    ).toBeTruthy();
  });

  it("labels the chart gap like the Status card, singular and coloured", async () => {
    // Fri Dec 18: 4 of 8 working days done, 2 tasks planned 2 × 4/8 = 1.
    vi.setSystemTime(at(2026, 12, 18));
    api.getPlanning.mockResolvedValue({
      ...mockup,
      issues: [
        issue("A-1", { story_points: null }),
        issue("A-2", { story_points: null }),
      ],
    });
    const { container } = render(
      <PlanningView
        active
        cache={{ current: null }}
        settingsError={null}
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />,
    );
    await screen.findByText("Behind by 1 task");
    expect(container.querySelector(".gap-label")?.textContent).toBe("−1 task");
    expect(container.querySelector(".gap.behind")).toBeTruthy();
  });

  it("puts the gap label left of the marker on the last day", async () => {
    vi.setSystemTime(at(2026, 12, 25));
    api.getPlanning.mockResolvedValue({ ...mockup, days_off: [] });
    const { container } = render(
      <PlanningView
        active
        cache={{ current: null }}
        settingsError={null}
        updater={updater}
        onSelect={vi.fn()}
        onView={vi.fn()}
      />,
    );
    await screen.findAllByText(/^Behind by/);
    const label = container.querySelector(".gap-label");
    expect(label?.getAttribute("text-anchor")).toBe("end");
  });

  it("shows a load error", async () => {
    api.getPlanning.mockRejectedValue({ code: "error", message: "boom" });
    show();
    expect(await screen.findByText("boom")).toBeTruthy();
  });
});
