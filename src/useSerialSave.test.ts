import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSerialSave } from "./useSerialSave";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("useSerialSave", () => {
  it("submits latest value after in-flight one", async () => {
    const resolvers: Array<() => void> = [];
    const send = vi.fn(
      () => new Promise<void>((resolve) => resolvers.push(resolve)),
    );
    const { result } = renderHook(() => useSerialSave<number>(send));

    act(() => {
      result.current.submit(1);
      result.current.submit(2);
      result.current.submit(3);
    });
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenLastCalledWith(1);
    expect(result.current.status).toBe("saving");

    await act(async () => {
      resolvers[0]();
    });
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith(3);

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
});
