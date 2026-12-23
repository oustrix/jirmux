import { beforeEach, describe, expect, it, vi } from "vitest";

const { open, ask } = vi.hoisted(() => ({ open: vi.fn(), ask: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open, ask }));
const menu = vi.hoisted(() => ({
  made: [] as { items: { action: () => void }[] }[],
  popup: vi.fn(),
}));
vi.mock("@tauri-apps/api/menu", () => ({
  Menu: {
    new: async (opts: { items: { action: () => void }[] }) => {
      menu.made.push(opts);
      return { popup: menu.popup };
    },
  },
}));

import {
  confirmDeleteAgent,
  confirmDeleteChat,
  confirmDeleteComments,
  confirmResetAgent,
  pickFolder,
  showChatMenu,
  tildify,
} from "./dialog";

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

describe("showChatMenu", () => {
  it("makes the menu once and deletes the chat it was shown for", async () => {
    const a = vi.fn();
    const b = vi.fn();
    await showChatMenu(a);
    await showChatMenu(b);
    expect(menu.made).toHaveLength(1);
    expect(menu.popup).toHaveBeenCalledTimes(2);
    menu.made[0].items[0].action();
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledOnce();
  });
});

describe("confirmDeleteChat", () => {
  it("names the chat and says the transcript stays", async () => {
    ask.mockResolvedValue(true);
    expect(await confirmDeleteChat("Fix it", false)).toBe(true);
    const [text, opts] = ask.mock.calls[0];
    expect(text).toContain('"Fix it"');
    expect(text).toContain("claude --resume");
    expect(text).not.toContain("stopped");
    expect(opts).toMatchObject({ okLabel: "Delete", kind: "warning" });
    await confirmDeleteChat("Fix it", true);
    expect(ask.mock.calls[1][0]).toContain("Claude Code is stopped here");
  });
});

describe("confirmDeleteComments", () => {
  it("says how many are lost", async () => {
    ask.mockReset().mockResolvedValue(false);
    expect(await confirmDeleteComments(3)).toBe(false);
    expect(ask.mock.calls[0][1].title).toBe("Delete 3 comments?");
    await confirmDeleteComments(1);
    expect(ask.mock.calls[1][1].title).toBe("Delete the comment?");
  });
});

describe("confirming what is done to an agent", () => {
  it("names the agent", async () => {
    ask.mockReset().mockResolvedValue(true);
    expect(await confirmResetAgent("Architect")).toBe(true);
    expect(ask.mock.calls[0][1]).toMatchObject({
      title: 'Reset "Architect"?',
      okLabel: "Reset",
    });
    expect(await confirmDeleteAgent("Docs")).toBe(true);
    expect(ask.mock.calls[1][1]).toMatchObject({
      title: 'Delete "Docs"?',
      okLabel: "Delete",
    });
  });
});
