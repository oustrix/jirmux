import { afterEach, expect, it, vi } from "vitest";
import { readList, writeList } from "./storedList";

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

it("is empty by default and returns what was written", () => {
  expect(readList("k")).toEqual([]);
  writeList("k", ["Closed", "Done"]);
  expect(readList("k")).toEqual(["Closed", "Done"]);
});

it("ignores broken stored values", () => {
  for (const [raw, want] of [
    ["{oops", []],
    ['"Closed"', []],
    ['["Closed", 1, null]', ["Closed"]],
  ] as const) {
    localStorage.setItem("k", raw);
    expect(readList("k")).toEqual(want);
  }
});

it("survives unavailable storage", () => {
  const fail = () => {
    throw new Error("denied");
  };
  vi.stubGlobal("localStorage", { getItem: fail, setItem: fail });
  expect(readList("k")).toEqual([]);
  expect(() => writeList("k", ["Closed"])).not.toThrow();
});
