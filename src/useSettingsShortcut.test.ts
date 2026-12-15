import { cleanup, fireEvent, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useSettingsShortcut } from "./useSettingsShortcut";

afterEach(cleanup);

describe("useSettingsShortcut", () => {
  it("opens settings on Cmd+,", () => {
    const open = vi.fn();
    renderHook(() => useSettingsShortcut(open));
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("ignores a plain comma and other modifiers", () => {
    const open = vi.fn();
    renderHook(() => useSettingsShortcut(open));
    fireEvent.keyDown(window, { key: "," });
    fireEvent.keyDown(window, { key: ",", ctrlKey: true });
    fireEvent.keyDown(window, { key: ",", metaKey: true, altKey: true });
    fireEvent.keyDown(window, { key: ".", metaKey: true });
    expect(open).not.toHaveBeenCalled();
  });

  it("stops listening after unmount", () => {
    const open = vi.fn();
    const { unmount } = renderHook(() => useSettingsShortcut(open));
    unmount();
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(open).not.toHaveBeenCalled();
  });
});
