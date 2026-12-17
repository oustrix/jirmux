import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createSerialQueue, useSerialSave } from "./useSerialSave";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("useSerialSave", () => {
  it("submits latest value after in-flight one", async () => {
    const resolvers: Array<() => void> = [];
    const send = vi.fn(
      (_: number) => new Promise<void>((resolve) => resolvers.push(resolve)),
    );
    const { result } = renderHook(() => useSerialSave<number>(send));

    act(() => {
      result.current.submit(1);
      result.current.submit(2);
      result.current.submit(3);
    });
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.lastCall?.[0]).toBe(1);
    expect(result.current.status).toBe("saving");

    await act(async () => {
      resolvers[0]();
    });
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.lastCall?.[0]).toBe(3);

    await act(async () => {
      resolvers[1]();
    });
    expect(send).toHaveBeenCalledTimes(2);
    expect(result.current.status).toBe("saved");
  });

  it("reports error and keeps going", async () => {
    const send = vi
      .fn<(v: number) => Promise<void>>()
      .mockRejectedValueOnce({ code: "error", message: "x" })
      .mockResolvedValueOnce(undefined);
    const { result } = renderHook(() => useSerialSave<number>(send));

    await act(async () => {
      result.current.submit(1);
    });
    expect(result.current.status).toBe("error");
    expect(result.current.error?.message).toBe("x");

    await act(async () => {
      result.current.submit(2);
    });
    expect(result.current.status).toBe("saved");
    expect(result.current.error).toBeNull();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });
    expect(result.current.status).toBe("idle");
  });

  it("tells send whether its value is still the latest", async () => {
    const resolvers: Array<() => void> = [];
    const seen: Array<[number, () => boolean]> = [];
    const send = vi.fn(
      (v: number, ctx: { isLatest: () => boolean }) =>
        new Promise<void>((resolve) => {
          seen.push([v, ctx.isLatest]);
          resolvers.push(resolve);
        }),
    );
    const { result } = renderHook(() => useSerialSave<number>(send));
    act(() => result.current.submit(1));
    expect(seen[0][1]()).toBe(true);
    act(() => result.current.submit(2));
    expect(seen[0][1]()).toBe(false);
    await act(async () => resolvers[0]());
    expect(seen[1][0]).toBe(2);
    expect(seen[1][1]()).toBe(true);
    await act(async () => resolvers[1]());
  });

  it("supersede makes the value in flight outdated", async () => {
    let isLatest: () => boolean = () => true;
    const send = vi.fn(
      (_: number, ctx: { isLatest: () => boolean }) =>
        new Promise<void>(() => {
          isLatest = ctx.isLatest;
        }),
    );
    const { result } = renderHook(() => useSerialSave<number>(send));
    act(() => result.current.submit(1));
    let outside: () => boolean = () => false;
    act(() => {
      outside = result.current.supersede();
    });
    expect(isLatest()).toBe(false);
    expect(outside()).toBe(true);
    act(() => result.current.submit(2));
    expect(outside()).toBe(false);
  });

  it("with key, skips a value equal to the latest one queued or in flight", async () => {
    const resolvers: Array<() => void> = [];
    const send = vi.fn(
      (_: { n: number }) =>
        new Promise<void>((resolve) => resolvers.push(resolve)),
    );
    const { result } = renderHook(() =>
      useSerialSave(send, { key: (v: { n: number }) => String(v.n) }),
    );
    let accepted: boolean[] = [];
    act(() => {
      accepted = [
        result.current.submit({ n: 1 }),
        result.current.submit({ n: 1 }),
        result.current.submit({ n: 2 }),
        result.current.submit({ n: 2 }),
        result.current.submit({ n: 1 }),
      ];
    });
    expect(accepted).toEqual([true, false, true, false, true]);
    await act(async () => resolvers[0]());
    // {n: 2} was replaced in the queue by {n: 1}.
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[1][0]).toEqual({ n: 1 });
    await act(async () => resolvers[1]());
    // Once the latest has finished, the same value can be sent again.
    act(() => {
      expect(result.current.submit({ n: 1 })).toBe(true);
    });
    expect(send).toHaveBeenCalledTimes(3);
  });

  it("skipIfFailed skips only a value whose last send failed", async () => {
    const send = vi
      .fn<(v: number) => Promise<void>>()
      .mockRejectedValueOnce("x")
      .mockResolvedValue(undefined);
    const { result } = renderHook(() =>
      useSerialSave(send, { key: (v: number) => String(v) }),
    );
    await act(async () => {
      result.current.submit(1);
    });
    act(() => {
      expect(result.current.submit(1, { skipIfFailed: true })).toBe(false);
    });
    expect(send).toHaveBeenCalledTimes(1);
    await act(async () => {
      expect(result.current.submit(1)).toBe(true);
    });
    expect(send).toHaveBeenCalledTimes(2);
    // It succeeded now, so it is no longer skipped.
    await act(async () => {
      expect(result.current.submit(1, { skipIfFailed: true })).toBe(true);
    });
    expect(send).toHaveBeenCalledTimes(3);
  });
});

describe("createSerialQueue", () => {
  it("reports the last send's outcome once it runs dry", async () => {
    const resolvers: Array<() => void> = [];
    const rejecters: Array<(e: unknown) => void> = [];
    const settled = vi.fn();
    const q = createSerialQueue<number>(
      () =>
        new Promise<void>((res, rej) => {
          resolvers.push(res);
          rejecters.push(rej);
        }),
      { onSettled: settled },
    );
    q.submit(1);
    q.submit(2);
    rejecters[0]("first failed");
    await vi.waitFor(() => expect(resolvers.length).toBe(2));
    expect(settled).not.toHaveBeenCalled();
    resolvers[1]();
    await vi.waitFor(() => expect(settled).toHaveBeenCalledTimes(1));
    expect(settled).toHaveBeenLastCalledWith(null);
    q.submit(3);
    rejecters[2]({ code: "error", message: "x" });
    await vi.waitFor(() => expect(settled).toHaveBeenCalledTimes(2));
    expect(settled.mock.lastCall?.[0]?.message).toBe("x");
  });

  it("runs one send at a time without a component", async () => {
    const resolvers: Array<() => void> = [];
    const send = vi.fn(
      (_: number) => new Promise<void>((r) => resolvers.push(r)),
    );
    const q = createSerialQueue<number>(send);
    q.submit(1);
    q.submit(2);
    expect(send).toHaveBeenCalledTimes(1);
    resolvers[0]();
    await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.lastCall?.[0]).toBe(2);
  });

  it("forgetFailed lets skipIfFailed send the failed value again", async () => {
    const send = vi.fn((_: number) => Promise.reject("nope"));
    const settled = vi.fn();
    const q = createSerialQueue<number>(send, {
      key: String,
      onSettled: settled,
    });
    q.submit(1);
    await vi.waitFor(() => expect(settled).toHaveBeenCalledTimes(1));
    expect(q.submit(1, { skipIfFailed: true })).toBe(false);
    q.forgetFailed();
    expect(q.submit(1, { skipIfFailed: true })).toBe(true);
    expect(send).toHaveBeenCalledTimes(2);
  });
});
