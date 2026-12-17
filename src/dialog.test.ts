import { beforeEach, describe, expect, it, vi } from "vitest";

const open = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/plugin-dialog", () => ({ open }));

import { pickFolder, tildify } from "./dialog";

describe("pickFolder", () => {
  beforeEach(() => open.mockReset());

  it("opens a single-directory picker and returns the path", async () => {
    open.mockResolvedValue("/Users/a/go");
    expect(await pickFolder()).toBe("/Users/a/go");
    expect(open).toHaveBeenCalledWith({ directory: true, multiple: false });
  });

  it("returns null on cancel", async () => {
    open.mockResolvedValue(null);
    expect(await pickFolder()).toBeNull();
  });
});

describe("tildify", () => {
  it("replaces the home prefix with ~", () => {
    expect(tildify("/Users/a/go", "/Users/a")).toBe("~/go");
  });

  it("turns home itself into ~", () => {
    expect(tildify("/Users/a", "/Users/a")).toBe("~");
  });

  it("leaves other paths unchanged", () => {
    expect(tildify("/opt/x", "/Users/a")).toBe("/opt/x");
    expect(tildify("/Users/ab", "/Users/a")).toBe("/Users/ab");
  });
});
