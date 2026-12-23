import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { forgetKept } from "./useKept";
import { useReview } from "./useReview";

beforeEach(() => {
  localStorage.clear();
  forgetKept();
});
afterEach(cleanup);

const seen = { a: { stamp: "1", hash: null } };

it("is shared by all who show it, and outlives a restart", () => {
  const one = renderHook(() => useReview("A-1"));
  const two = renderHook(() => useReview("A-1"));
  act(() => one.result.current[1]((r) => ({ ...r, viewed: seen })));
  expect(two.result.current[0].viewed).toEqual(seen);
  one.unmount();
  two.unmount();
  forgetKept();
  expect(renderHook(() => useReview("A-1")).result.current[0].viewed).toEqual(
    seen,
  );
  expect(renderHook(() => useReview("A-2")).result.current[0].viewed).toEqual(
    {},
  );
});

it("starts anew when what is stored cannot be read", () => {
  localStorage.setItem("jirmux.review-comments:A-1", "{oops");
  expect(renderHook(() => useReview("A-1")).result.current[0].comments).toEqual(
    [],
  );
});

it("tells when comments cannot be stored, until they are", () => {
  const { result } = renderHook(() => useReview("A-1"));
  const write = () =>
    act(() => result.current[1]((r) => ({ ...r, comments: [] })));
  const full = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("full");
  });
  act(() => result.current[1]((r) => ({ ...r, viewed: seen })));
  expect(result.current[2]).toBe(false);
  write();
  expect(result.current[2]).toBe(true);
  full.mockRestore();
  write();
  expect(result.current[2]).toBe(false);
});
