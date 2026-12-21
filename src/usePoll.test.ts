import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePoll } from "./usePoll";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("usePoll", () => {
  it("asks nothing while inactive and at once when active", async () => {
    const fn = vi.fn(async () => 1);
    const { rerender, result } = renderHook(
      ({ active }) => usePoll(fn, 1000, { active }),
      { initialProps: { active: false } },
    );
    await act(async () => vi.advanceTimersByTimeAsync(3000));
    expect(fn).not.toHaveBeenCalled();
    rerender({ active: true });
    await act(async () => {});
    expect(result.current.data).toBe(1);
    rerender({ active: false });
    await act(async () => vi.advanceTimersByTimeAsync(3000));
    expect(fn).toHaveBeenCalledTimes(1);
    expect(result.current.data).toBe(1);
  });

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

  it("refresh clears the current error at once", async () => {
    let reject: (e: unknown) => void = () => {};
    const fn = vi
      .fn<() => Promise<number>>()
      .mockRejectedValueOnce("boom")
      .mockReturnValueOnce(
        new Promise((_, r) => {
          reject = r;
        }),
      );
    const { result } = renderHook(() => usePoll(fn, 10_000));
    await act(async () => {});
    expect(result.current.error).toEqual({ code: "error", message: "boom" });
    act(() => result.current.refresh());
    expect(result.current.error).toBeNull();
    await act(async () => reject("again"));
    expect(result.current.error).toEqual({ code: "error", message: "again" });
  });

  it("refresh during a request drops its answer and asks again", async () => {
    const answers: ((n: number) => void)[] = [];
    const fn = vi.fn(
      () =>
        new Promise<number>((r) => {
          answers.push(r);
        }),
    );
    const { result } = renderHook(() => usePoll(fn, 10_000));
    await act(async () => {});
    expect(fn).toHaveBeenCalledTimes(1);
    act(() => result.current.refresh());
    // No overlap: the new request waits for the one in flight.
    expect(fn).toHaveBeenCalledTimes(1);
    await act(async () => answers[0](1));
    // The answer predates the refresh: not applied, a new request follows.
    expect(result.current.data).toBeNull();
    expect(fn).toHaveBeenCalledTimes(2);
    await act(async () => answers[1](2));
    expect(result.current.data).toBe(2);
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it("several refreshes during a request collapse into one", async () => {
    const answers: ((n: number) => void)[] = [];
    const fn = vi.fn(
      () =>
        new Promise<number>((r) => {
          answers.push(r);
        }),
    );
    const { result } = renderHook(() => usePoll(fn, 10_000));
    await act(async () => {});
    act(() => {
      result.current.refresh();
      result.current.refresh();
    });
    await act(async () => answers[0](1));
    await act(async () => answers[1](2));
    expect(fn).toHaveBeenCalledTimes(2);
    expect(result.current.data).toBe(2);
  });

  it("pauseOn stops interval requests until refresh", async () => {
    const fn = vi
      .fn<() => Promise<number>>()
      .mockRejectedValueOnce({ code: "not_configured", message: "nc" })
      .mockResolvedValue(1);
    const { result } = renderHook(() =>
      usePoll(fn, 1000, { pauseOn: (e) => e.code === "not_configured" }),
    );
    await act(async () => {});
    expect(result.current.error?.code).toBe("not_configured");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(fn).toHaveBeenCalledTimes(1);
    await act(async () => result.current.refresh());
    expect(fn).toHaveBeenCalledTimes(2);
    expect(result.current.data).toBe(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(fn).toHaveBeenCalledTimes(3);
  });

  it("pauseOn ignores other errors", async () => {
    const fn = vi.fn().mockRejectedValue("boom");
    renderHook(() =>
      usePoll(fn, 1000, { pauseOn: (e) => e.code === "not_configured" }),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(fn).toHaveBeenCalledTimes(3);
  });

  it("pauseOn does not pause a poll that already has data", async () => {
    const fn = vi
      .fn<() => Promise<number>>()
      .mockResolvedValueOnce(1)
      .mockRejectedValueOnce({ code: "not_configured", message: "nc" })
      .mockResolvedValue(2);
    const { result } = renderHook(() =>
      usePoll(fn, 1000, { pauseOn: (e) => e.code === "not_configured" }),
    );
    await act(async () => {});
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(result.current.data).toBe(1);
    expect(result.current.error?.code).toBe("not_configured");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(fn).toHaveBeenCalledTimes(3);
    expect(result.current.data).toBe(2);
    expect(result.current.error).toBeNull();
  });
});
