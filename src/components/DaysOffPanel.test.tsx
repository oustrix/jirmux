import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ addDayOff: vi.fn(), removeDayOff: vi.fn() }));
vi.mock("../api", () => api);

import DaysOffPanel from "./DaysOffPanel";

const vacation = { from: "2026-12-24", to: "2026-12-25", label: "Vacation" };

describe("DaysOffPanel", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("adds a day off from the form", async () => {
    const saved = [{ from: "2026-12-31", to: "2026-12-31", label: "New Year" }];
    api.addDayOff.mockResolvedValue(saved);
    const onChanged = vi.fn();
    render(<DaysOffPanel daysOff={[]} onChanged={onChanged} />);
    fireEvent.click(screen.getByText("+ Add day off"));
    fireEvent.change(screen.getByLabelText("From"), {
      target: { value: "2026-12-31" },
    });
    fireEvent.change(screen.getByLabelText("Label"), {
      target: { value: "New Year" },
    });
    fireEvent.click(screen.getByText("Add"));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(saved));
    expect(api.addDayOff).toHaveBeenCalledWith(
      "2026-12-31",
      "2026-12-31",
      "New Year",
    );
    expect(screen.queryByLabelText("From")).toBeNull();
  });

  it("shows why adding failed", async () => {
    api.addDayOff.mockRejectedValue({
      code: "error",
      message: "Invalid date: x",
    });
    render(<DaysOffPanel daysOff={[]} onChanged={vi.fn()} />);
    fireEvent.click(screen.getByText("+ Add day off"));
    fireEvent.change(screen.getByLabelText("From"), {
      target: { value: "2026-12-31" },
    });
    fireEvent.click(screen.getByText("Add"));
    expect(await screen.findByText("Invalid date: x")).toBeTruthy();
  });

  it("removes a day off", async () => {
    api.removeDayOff.mockResolvedValue([]);
    const onChanged = vi.fn();
    render(<DaysOffPanel daysOff={[vacation]} onChanged={onChanged} />);
    expect(screen.getByText("Dec 24 – Dec 25")).toBeTruthy();
    expect(screen.getByText("· Vacation")).toBeTruthy();
    fireEvent.click(screen.getByTitle("Remove"));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith([]));
    expect(api.removeDayOff).toHaveBeenCalledWith("2026-12-24", "2026-12-25");
  });
});
