import { describe, expect, it } from "vitest";
import { updatedAt } from "./time";

describe("updatedAt", () => {
  const now = new Date(2026, 11, 17, 12, 0, 0);

  it("shows only the time for today", () => {
    expect(updatedAt(new Date(2026, 11, 17, 9, 5, 7), now)).toBe("09:05:07");
  });

  it("adds the date for another day", () => {
    expect(updatedAt(new Date(2026, 11, 16, 18, 23, 4), now)).toBe(
      "16 Dec 18:23:04",
    );
  });

  it("adds the year for another year", () => {
    expect(updatedAt(new Date(2025, 11, 31, 23, 0, 0), now)).toBe(
      "31 Dec 2025 23:00:00",
    );
  });
});
