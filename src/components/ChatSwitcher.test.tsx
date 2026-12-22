import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { ActiveChat } from "../api";
import { active } from "../chat.fixture";
import ChatSwitcher, { ChatSwitch } from "./ChatSwitcher";

afterEach(cleanup);

const show = (chats: ActiveChat[]) => {
  const open = vi.fn();
  render(
    <ChatSwitch value={{ chats, open }}>
      <div inert>
        <ChatSwitcher />
      </div>
      <main>
        <ChatSwitcher />
      </main>
    </ChatSwitch>,
  );
  const main = screen.getByRole("main");
  const rows = () =>
    [...main.querySelectorAll(".chat-switch-pop button")].map(
      (b) => b.textContent,
    );
  return { open, main, rows };
};
const cmdJ = () => fireEvent.keyDown(window, { code: "KeyJ", metaKey: true });
const chats = [
  active("c1", { state: "needs_you", asks: "plan" }),
  active("c2", { state: "finished", title: null }),
  active("c3"),
];

it("counts the waiting and the working chats", () => {
  const { main } = show(chats);
  const button = main.querySelector("button");
  expect(button?.textContent).toBe("21Chats ▾");
  expect(button?.querySelector(".chat-dot")?.className).toContain("needs_you");
});

it("Cmd+J opens the menu of the page on screen; arrows and a click pick", () => {
  const { open, main, rows } = show(chats);
  cmdJ();
  expect(document.querySelectorAll(".chat-switch-pop")).toHaveLength(1);
  expect(rows()).toEqual([
    "Title c1needs you: planA-1 · Do the thing",
    "New chatfinishedA-1 · Do the thing",
    "Title c3workingA-1 · Do the thing",
  ]);
  const focused = () => document.activeElement?.textContent;
  expect(focused()).toContain("Title c1");
  fireEvent.keyDown(document.activeElement as Element, { key: "ArrowUp" });
  expect(focused()).toContain("Title c3");
  fireEvent.click(document.activeElement as Element);
  expect(open).toHaveBeenCalledWith(chats[2]);
  expect(main.querySelector(".chat-switch-pop")).toBeNull();
});

it("Escape closes the menu and goes no further", () => {
  const { main, rows } = show([]);
  cmdJ();
  expect(main.textContent).toContain("No active chats");
  const esc = fireEvent.keyDown(main, { key: "Escape" });
  expect(esc).toBe(false);
  expect(rows()).toEqual([]);
  expect(main.querySelector(".chat-switch-pop")).toBeNull();
});
