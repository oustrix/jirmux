import { beforeEach, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: tauri.listen }));

import { onOpenChat } from "./api";

const chat = { id: "c1", issue: { key: "A-1" } };
let click: () => void;

beforeEach(() => {
  tauri.invoke.mockReset().mockResolvedValue(null);
  tauri.listen.mockReset().mockImplementation(async (_name, cb) => {
    click = cb;
    return () => {};
  });
});

it("tells the click that started jirmux", async () => {
  tauri.invoke.mockResolvedValueOnce(chat);
  const opened = vi.fn();
  await onOpenChat(opened);
  await vi.waitFor(() => expect(opened).toHaveBeenCalledWith(chat));
  expect(opened).toHaveBeenCalledTimes(1);
});

it("tells later clicks, and nothing without one", async () => {
  const opened = vi.fn();
  await onOpenChat(opened);
  await vi.waitFor(() => expect(tauri.invoke).toHaveBeenCalledTimes(1));
  expect(opened).not.toHaveBeenCalled();
  tauri.invoke.mockResolvedValueOnce(chat);
  click();
  await vi.waitFor(() => expect(opened).toHaveBeenCalledWith(chat));
});
