import { renderHook } from "@testing-library/react";
import { useLayoutEffect } from "react";
import { expect, it, vi } from "vitest";
import { useTauriEvent } from "./useTauriEvent";

it("an event right after a render gets the callback of that render", () => {
  let emit: (n: number) => void = () => {};
  const subscribe = (cb: (n: number) => void) => {
    emit = cb;
    return Promise.resolve(() => {});
  };
  const seen = vi.fn();
  const { rerender } = renderHook(
    ({ view }) => {
      useTauriEvent(subscribe, (n) => seen(view, n));
      // What is on screen is new already; effects may come later.
      useLayoutEffect(() => {
        if (view === "new") emit(1);
      }, [view]);
    },
    { initialProps: { view: "old" } },
  );
  rerender({ view: "new" });
  expect(seen.mock.calls).toEqual([["new", 1]]);
});
