import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn() }));

import { formatVersion, install } from "./updater";

type Ev =
  | { event: "Started"; data: { contentLength?: number } }
  | { event: "Progress"; data: { chunkLength: number } }
  | { event: "Finished" };

function fakeUpdate(events: Ev[]) {
  return {
    downloadAndInstall: vi.fn(async (cb: (e: Ev) => void) => {
      events.forEach(cb);
    }),
  };
}

describe("updater", () => {
  it("formatVersion adds v once", () => {
    expect(formatVersion("0.2.0")).toBe("v0.2.0");
    expect(formatVersion("v0.2.0")).toBe("v0.2.0");
  });

  it("install reports percentage", async () => {
    const onProgress = vi.fn();
    const u = fakeUpdate([
      { event: "Started", data: { contentLength: 200 } },
      { event: "Progress", data: { chunkLength: 50 } },
      { event: "Progress", data: { chunkLength: 50 } },
      { event: "Progress", data: { chunkLength: 100 } },
      { event: "Finished" },
    ]);
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    await install(u as any, onProgress);
    const calls = onProgress.mock.calls.map((c) => c[0]);
    expect(calls).toContain(25);
    expect(calls).toContain(50);
    expect(calls[calls.length - 1]).toBe(100);
  });

  it("install reports null without contentLength", async () => {
    const onProgress = vi.fn();
    const u = fakeUpdate([
      { event: "Started", data: {} },
      { event: "Progress", data: { chunkLength: 50 } },
      { event: "Finished" },
    ]);
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    await install(u as any, onProgress);
    expect(onProgress.mock.calls.every((c) => c[0] === null)).toBe(true);
  });
});
