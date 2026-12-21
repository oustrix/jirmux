import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockup, monday, sprint } from "../planning.fixture";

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
      sprintName="S12"
      boardError={null}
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

  it("shows a load error", async () => {
    api.getPlanning.mockRejectedValue({ code: "error", message: "boom" });
    show();
    expect(await screen.findByText("boom")).toBeTruthy();
  });
});
