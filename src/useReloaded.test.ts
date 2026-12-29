import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useReloaded } from "./useReloaded";

it("asks once more after a burst, and shows the last answer", async () => {
  const answers: ((n: number) => void)[] = [];
  const fetch = vi.fn(() => new Promise<number>((r) => answers.push(r)));
  const { result } = renderHook(() => useReloaded(fetch, 0));
  act(() => {
    for (let i = 0; i < 5; i++) result.current[1]();
  });
  expect(fetch).toHaveBeenCalledTimes(1);
  await act(async () => answers[0](1));
  expect(fetch).toHaveBeenCalledTimes(2);
  await act(async () => answers[1](2));
  expect(result.current[0]).toBe(2);
  expect(fetch).toHaveBeenCalledTimes(2);
});

it("goes on after a failure", async () => {
  const fetch = vi.fn().mockRejectedValueOnce("no").mockResolvedValue(1);
  const { result } = renderHook(() => useReloaded<number>(fetch, 0));
  await act(async () => {});
  await act(async () => result.current[1]());
  expect(result.current[0]).toBe(1);
});
