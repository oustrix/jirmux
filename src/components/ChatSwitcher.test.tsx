import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActiveChat, PipelineSummary } from "../api";
import { active, issue, pipeline } from "../chat.fixture";
import ChatSwitcher, { ChatSwitch } from "./ChatSwitcher";

afterEach(cleanup);

const show = (chats: ActiveChat[], pipelines: PipelineSummary[] = []) => {
  const open = vi.fn();
  const openPipeline = vi.fn();
  render(
    <ChatSwitch value={{ chats, open, pipelines, openPipeline }}>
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
  return { open, openPipeline, main, rows };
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

describe("with pipelines", () => {
  const of = (key: string) => ({ ...issue, key });
  const pipelines = [
    pipeline("A-2", {
      step: "Approve",
      state: "needs_you",
      label: "approve the solution",
    }),
    pipeline("A-3", { step: "Ready", state: "finished", label: "ready" }),
    pipeline("A-4", { since: Date.now() / 1000 - 12 * 60 - 5 }),
    pipeline("A-5", { state: "not_running", label: "usage limit" }),
  ];
  const chats = [
    active("asks", { state: "needs_you", asks: "permission" }),
    active("broke", { state: "failed" }),
    active("own", { issue: of("A-4"), agent: true }),
    active("mine", { issue: of("A-4") }),
    // Nothing is listed about A-5, so its agent's chat is all there is.
    active("paused", { issue: of("A-5"), agent: true }),
  ];
  const task = (key: string) => `${key} · Do the thing`;

  it("lists them with the chats by state, a working agent's chat left out", () => {
    const { main, rows } = show(chats, pipelines);
    cmdJ();
    expect(rows()).toEqual([
      `Approveneeds you: approve the solution${task("A-2")}`,
      `Title asksneeds you: permission${task("A-1")}`,
      `Title brokefailed${task("A-1")}`,
      `Readyready${task("A-3")}`,
      `Code12m${task("A-4")}`,
      `Title mineworking${task("A-4")}`,
      `Title pausedworking${task("A-5")}`,
    ]);
    // Each row is counted once.
    expect(main.querySelector("button")?.textContent).toBe("43Chats ▾");
  });

  it("keeps an agent's chat with an open request", () => {
    const { rows } = show(
      [
        active("own", {
          issue: of("A-4"),
          agent: true,
          state: "needs_you",
          asks: "question",
        }),
      ],
      [pipeline("A-4")],
    );
    cmdJ();
    expect(rows()).toHaveLength(2);
  });

  it("opens the pipeline of a row", () => {
    const { open, openPipeline, main } = show([], pipelines);
    cmdJ();
    fireEvent.click(document.activeElement as Element);
    expect(openPipeline).toHaveBeenCalledWith(pipelines[0].issue);
    expect(open).not.toHaveBeenCalled();
    expect(main.querySelector(".chat-switch-pop")).toBeNull();
  });

  it("lists one that holds no work, and does not count it as waiting", () => {
    const solved = pipeline("A-6", {
      step: "Approve",
      state: "needs_you",
      asks: "approve the solution",
      agent: null,
      calls: false,
      decisions: { all: 2, yours: 1 },
    });
    const { main, rows } = show([], [solved, pipeline("A-4", { since: null })]);
    expect(main.querySelector("button")?.textContent).toBe("1Chats ▾");
    cmdJ();
    expect(rows()).toEqual([
      `Codepipeline: code${task("A-4")}`,
      `ApproveSolution ready · 2 decisions, 1 is yours${task("A-6")}`,
    ]);
  });
});
