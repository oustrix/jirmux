import { expect, it } from "vitest";
import { level, timeLeft, tokens } from "./chatStatus";

it("colours like the status line", () => {
  expect([0, 49, 50, 79, 80, 100].map(level)).toEqual([
    "ok",
    "ok",
    "warn",
    "warn",
    "bad",
    "bad",
  ]);
});

it("shortens tokens", () => {
  expect([0, 999, 85_400, 999_400, 999_600, 1_000_000].map(tokens)).toEqual([
    "0",
    "999",
    "85k",
    "999k",
    "1.0M",
    "1.0M",
  ]);
});

it("tells the time left", () => {
  const now = new Date("2026-12-22T10:00:00Z");
  const at = (min: number) => now.getTime() / 1000 + min * 60;
  expect([-5, 0, 45, 125, 37 * 60].map((m) => timeLeft(at(m), now))).toEqual([
    "now",
    "0m",
    "45m",
    "2h05m",
    "1d13h",
  ]);
});
