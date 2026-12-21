import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getCollapsed, saveCollapsed } from "./collapsedStatuses";

const KEY = "jirmux.collapsedStatuses";
let store: Map<string, string>;

beforeEach(() => {
  store = new Map();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
  });
});
afterEach(() => vi.unstubAllGlobals());

it("is empty by default and returns what was saved", () => {
  expect(getCollapsed()).toEqual([]);
  saveCollapsed(["Closed", "Done"]);
  expect(getCollapsed()).toEqual(["Closed", "Done"]);
});

it("ignores broken stored values", () => {
  for (const [raw, want] of [
    ["{oops", []],
    ['"Closed"', []],
    ['["Closed", 1, null]', ["Closed"]],
  ] as const) {
    store.set(KEY, raw);
    expect(getCollapsed()).toEqual(want);
  }
});

it("survives unavailable storage", () => {
  const fail = () => {
    throw new Error("denied");
  };
  vi.stubGlobal("localStorage", { getItem: fail, setItem: fail });
  expect(getCollapsed()).toEqual([]);
  expect(() => saveCollapsed(["Closed"])).not.toThrow();
});
