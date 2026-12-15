import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";

const h = vi.hoisted(() => ({
  check: vi.fn(),
  relaunch: vi.fn(),
  getVersion: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: h.check }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: h.relaunch }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: h.getVersion }));

import { useUpdater } from "./useUpdater";

beforeEach(() => {
  vi.useFakeTimers();
  h.check.mockReset();
  h.relaunch.mockReset();
  h.getVersion.mockReset().mockResolvedValue("0.1.0");
});
afterEach(() => vi.useRealTimers());

const flush = () => act(async () => {});

describe("useUpdater", () => {
  it("available after mount check", async () => {
    h.check.mockResolvedValue({ version: "0.2.0" });
    const { result } = renderHook(() => useUpdater());
    await flush();
    expect(result.current.state).toEqual({ kind: "available", version: "0.2.0" });
    expect(result.current.version).toBe("0.1.0");
  });

  it("null result is silent, manual check says upToDate", async () => {
    h.check.mockResolvedValue(null);
    const { result } = renderHook(() => useUpdater());
    await flush();
    expect(result.current.state).toEqual({ kind: "idle" });
    act(() => result.current.check());
    await flush();
    expect(result.current.state).toEqual({ kind: "upToDate" });
  });

  it("check error keeps board usable", async () => {
    h.check.mockRejectedValueOnce(new Error("offline"));
    const { result } = renderHook(() => useUpdater());
    await flush();
    expect(result.current.state).toEqual({ kind: "idle" });
    h.check.mockRejectedValueOnce("boom");
    act(() => result.current.check());
    await flush();
    expect(result.current.state).toEqual({ kind: "error", message: "boom" });
  });

  it("ignores install while busy", async () => {
    const dl = vi.fn(() => new Promise<void>(() => {}));
    h.check.mockResolvedValue({ version: "0.2.0", downloadAndInstall: dl });
    const { result } = renderHook(() => useUpdater());
    await flush();
    act(() => {
      result.current.install();
      result.current.install();
    });
    await flush();
    expect(dl).toHaveBeenCalledTimes(1);
  });

  it("periodic check does not clobber downloading", async () => {
    const dl = vi.fn(() => new Promise<void>(() => {}));
    h.check.mockResolvedValue({ version: "0.2.0", downloadAndInstall: dl });
    const { result } = renderHook(() => useUpdater(1000));
    await flush();
    act(() => result.current.install());
    await flush();
    expect(result.current.state.kind).toBe("downloading");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(h.check).toHaveBeenCalledTimes(1);
    expect(result.current.state.kind).toBe("downloading");
  });

  it("ready after install, restart calls relaunch", async () => {
    const dl = vi.fn().mockResolvedValue(undefined);
    h.check.mockResolvedValue({ version: "0.2.0", downloadAndInstall: dl });
    const { result } = renderHook(() => useUpdater());
    await flush();
    act(() => result.current.install());
    await flush();
    expect(result.current.state).toEqual({ kind: "ready", version: "0.2.0" });
    act(() => result.current.restart());
    await flush();
    expect(h.relaunch).toHaveBeenCalledTimes(1);
  });

  it("check resolving mid-download does not clobber state", async () => {
    const dl = vi.fn(() => new Promise<void>(() => {}));
    const upd = { version: "0.2.0", downloadAndInstall: dl };
    h.check.mockResolvedValueOnce(upd);
    const { result } = renderHook(() => useUpdater(1000));
    await flush();
    let resolve!: (v: unknown) => void;
    h.check.mockReturnValueOnce(new Promise((r) => (resolve = r)));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    act(() => result.current.install());
    await flush();
    expect(result.current.state.kind).toBe("downloading");
    await act(async () => resolve({ version: "0.3.0", downloadAndInstall: vi.fn() }));
    expect(result.current.state.kind).toBe("downloading");
    act(() => result.current.install());
    await flush();
    expect(dl).toHaveBeenCalledTimes(1);
  });

  it("silent null while available goes idle", async () => {
    h.check.mockResolvedValueOnce({ version: "0.2.0" });
    const { result } = renderHook(() => useUpdater(1000));
    await flush();
    h.check.mockResolvedValueOnce(null);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(result.current.state).toEqual({ kind: "idle" });
  });
});
