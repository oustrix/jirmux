import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePoll } from "./usePoll";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("usePoll", () => {
  it("board poll keeps last data on error", async () => {
    const fn = vi
      .fn<() => Promise<{ n: number }>>()
      .mockResolvedValueOnce({ n: 1 })
      .mockRejectedValueOnce("boom")
      .mockResolvedValueOnce({ n: 3 });
    const { result } = renderHook(() => usePoll(fn, 1000));
    await act(async () => {});
    expect(result.current.data).toEqual({ n: 1 });
    expect(result.current.error).toBeNull();
    expect(result.current.lastOk).toBeInstanceOf(Date);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(result.current.data).toEqual({ n: 1 });
    expect(result.current.error).toEqual({ code: "error", message: "boom" });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(result.current.data).toEqual({ n: 3 });
    expect(result.current.error).toBeNull();
  });

  it("does not overlap requests", async () => {
    const fn = vi.fn(() => new Promise<number>(() => {}));
    renderHook(() => usePoll(fn, 1000));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it("refresh triggers an immediate fetch", async () => {
    const fn = vi.fn(async () => 1);
    const { result } = renderHook(() => usePoll(fn, 10_000));
    await act(async () => {});
    expect(fn).toHaveBeenCalledTimes(1);
    await act(async () => {
      result.current.refresh();
    });
    expect(fn).toHaveBeenCalledTimes(2);
  });
});
