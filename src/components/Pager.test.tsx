import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PAGE, stubScrolling, swipeTo } from "../pager.fixture";
import Pager, { STALLED_MS } from "./Pager";

type Id = "a" | "b" | "c";
const onChange = vi.fn();
const onSettle = vi.fn();
const pager = (ids: Id[], current: Id, hidden: Id[] = []) => (
  <Pager
    pages={ids.map((id) => ({
      id,
      node: <p>{id}</p>,
      hidden: hidden.includes(id),
    }))}
    current={current}
    onChange={onChange}
    onSettle={onSettle}
  />
);
const strip = (c: HTMLElement) => c.querySelector(".pager") as HTMLElement;

beforeEach(() => {
  vi.useFakeTimers();
  stubScrolling();
  onChange.mockReset();
  onSettle.mockReset();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("Pager", () => {
  it("starts on the current page without an animation", () => {
    const spy = vi.spyOn(Element.prototype, "scrollTo");
    const { container } = render(pager(["a", "b"], "b"));
    expect(strip(container).scrollLeft).toBe(PAGE);
    expect(spy).not.toHaveBeenCalled();
  });

  it("reports the nearest page while swiping and the settled one at rest", () => {
    const { container } = render(pager(["a", "b"], "a"));
    act(() => swipeTo(strip(container), 0.4));
    expect(onChange).not.toHaveBeenCalled();
    act(() => swipeTo(strip(container), 0.6));
    expect(onChange).toHaveBeenCalledWith("b");
    expect(onSettle).not.toHaveBeenCalled();
    act(() => swipeTo(strip(container), 1));
    expect(onSettle).toHaveBeenCalledWith("b");
  });

  it("scrolls to a page chosen by the caller, reporting only the arrival", () => {
    const { container, rerender } = render(pager(["a", "b"], "a"));
    const el = strip(container);
    // A smooth scroll: starts now, arrives later.
    el.scrollTo = vi.fn() as never;
    rerender(pager(["a", "b"], "b"));
    expect(el.scrollTo).toHaveBeenCalledWith({
      left: PAGE,
      behavior: "smooth",
    });
    const step = (x: number) =>
      act(() => {
        el.scrollLeft = x;
        el.dispatchEvent(new Event("scroll"));
      });
    step(100);
    expect(onChange).not.toHaveBeenCalled();
    step(PAGE);
    expect(onChange).not.toHaveBeenCalled();
    expect(onSettle.mock.calls).toEqual([["b"]]);
  });

  it("lets the fingers take over a slide", () => {
    const { container, rerender } = render(pager(["a", "b"], "a"));
    const el = strip(container);
    el.scrollTo = vi.fn() as never;
    rerender(pager(["a", "b"], "b"));
    act(() => swipeTo(el, 0.1));
    expect(onChange).toHaveBeenCalledWith("a");
    act(() => swipeTo(el, 0));
    expect(onSettle).toHaveBeenCalledWith("a");
  });

  it("finishes a slide that stopped short", () => {
    const { container, rerender } = render(pager(["a", "b"], "a"));
    const el = strip(container);
    el.scrollTo = vi.fn() as never;
    rerender(pager(["a", "b"], "b"));
    act(() => {
      el.scrollLeft = 300;
      el.dispatchEvent(new Event("scroll"));
    });
    act(() => vi.advanceTimersByTime(2 * STALLED_MS));
    expect(el.scrollLeft).toBe(PAGE);
    expect(onChange).not.toHaveBeenCalled();
    expect(onSettle.mock.calls).toEqual([["b"]]);
  });

  it("settles even when there was nothing to scroll", () => {
    render(pager(["a", "b"], "a"));
    act(() => vi.advanceTimersByTime(STALLED_MS));
    expect(onSettle.mock.calls).toEqual([["a"]]);
  });

  it("stays on the current page when others go or hide", () => {
    const { container, rerender } = render(pager(["a", "b", "c"], "c", ["b"]));
    expect(strip(container).scrollLeft).toBe(PAGE);
    rerender(pager(["a", "b"], "a"));
    expect(strip(container).scrollLeft).toBe(0);
  });

  it("slides to a page that takes the place of a hidden one", () => {
    const { container, rerender } = render(pager(["a", "b"], "a"));
    const spy = vi.spyOn(strip(container), "scrollTo");
    rerender(pager(["a", "b", "c"], "c", ["b"]));
    expect(spy).toHaveBeenCalledWith({ left: PAGE, behavior: "smooth" });
  });

  it("keeps the page when the window is resized", () => {
    const { container } = render(pager(["a", "b"], "b"));
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      value: 3 * PAGE,
    });
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(strip(container).scrollLeft).toBe(3 * PAGE);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("makes only the current page interactive", () => {
    const { container } = render(pager(["a", "b"], "b"));
    const inert = [...container.querySelectorAll(".page")].map((p) =>
      p.hasAttribute("inert"),
    );
    expect(inert).toEqual([true, false]);
  });
});
