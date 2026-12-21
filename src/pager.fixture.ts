/** The width every element reports once `stubScrolling` ran. */
export const PAGE = 1000;

/**
 * jsdom has no layout: gives elements a width, and makes `scrollTo` arrive at
 * once and fire `scroll`, as a finished smooth scroll does.
 */
export function stubScrolling(): void {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    value: PAGE,
  });
  Element.prototype.scrollTo = function (this: Element, o?: unknown) {
    this.scrollLeft = (o as ScrollToOptions).left ?? 0;
    this.dispatchEvent(new Event("scroll"));
  } as Element["scrollTo"];
}

/** What a swipe does: the fingers move the strip to `pages` from its start. */
export function swipeTo(strip: Element, pages: number): void {
  strip.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaX: 10 }));
  strip.scrollLeft = pages * PAGE;
  strip.dispatchEvent(new Event("scroll"));
}
