import {
  cleanup,
  fireEvent,
  renderHook,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ watchChat: vi.fn() }));
vi.mock("./api", () => api);

import { useWatched } from "./useWatched";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("tells which chat is seen, in order and only with the focus", async () => {
  const said: (string | null)[] = [];
  // The first answer is late: the next call must wait for it.
  api.watchChat.mockImplementation(async (id: string | null) => {
    if (said.length === 0) await new Promise((r) => setTimeout(r, 20));
    said.push(id);
  });
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const { rerender, unmount } = renderHook(({ id }) => useWatched(id), {
    initialProps: { id: "a" },
  });
  rerender({ id: "b" });
  fireEvent.blur(window);
  fireEvent.focus(window);
  unmount();
  await waitFor(() => expect(said).toEqual(["a", null, "b", null, "b", null]));
  focus.mockReturnValue(false);
  renderHook(() => useWatched("c"));
  await new Promise((r) => setTimeout(r, 10));
  expect(said).toHaveLength(6);
});
