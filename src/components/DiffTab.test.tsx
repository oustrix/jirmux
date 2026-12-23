import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChangedFile, Changes, FileDiff, TaskRepo } from "../api";

const api = vi.hoisted(() => ({
  listTaskRepos: vi.fn(),
  getChanges: vi.fn(),
  getFileDiff: vi.fn(),
  getFileId: vi.fn(),
  listChats: vi.fn(),
  newChat: vi.fn(),
  sendChatMessage: vi.fn(),
}));
vi.mock("../api", () => api);
const dialog = vi.hoisted(() => ({ confirmDeleteComments: vi.fn() }));
vi.mock("../dialog", () => dialog);

import { issue } from "../chat.fixture";
import { showInDiff } from "../diffPlace";
import { forgetKept } from "../useKept";
import DiffTab from "./DiffTab";

const repo = (dir: string): TaskRepo => ({
  dir,
  path: `/wt/A-1/${dir}`,
  repo: `/src/${dir}`,
});
const file = (path: string, more: Partial<ChangedFile> = {}): ChangedFile => ({
  path,
  old_path: null,
  status: "modified",
  added: 1,
  removed: 1,
  binary: false,
  stamp: "1",
  ...more,
});
const changes = (files: ChangedFile[], more: Partial<Changes> = {}) => ({
  branch: "A-1",
  base: "master",
  bases: ["master", "test"],
  forked: true,
  commits: [{ sha: "c".repeat(40), subject: "Fix it" }],
  from: "f".repeat(40),
  to: null,
  files,
  cut: false,
  ...more,
});
const diff = (...lines: string[]): FileDiff => ({
  diff: { hunks: [{ old_start: 1, new_start: 1, lines }], cut: false },
  binary: false,
});

const onOpenChat = vi.fn();
const tab = () => render(<DiffTab issue={issue} onOpenChat={onOpenChat} />);
const opened = () => screen.getByRole("region").getAttribute("aria-label");
const press = (code: string, more = {}) =>
  fireEvent.keyDown(document.body, { code, ...more });
const pick = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
  api.getFileId.mockResolvedValue({ stamp: "1", hash: "h1" });
  onOpenChat.mockReset();
  localStorage.clear();
  forgetKept();
  Element.prototype.scrollIntoView = vi.fn();
  api.listTaskRepos.mockResolvedValue([repo("api"), repo("proto")]);
  api.getChanges.mockResolvedValue(changes([file("a.go"), file("b/c.go")]));
  api.getFileDiff.mockImplementation(async (_k, _d, _c, f: ChangedFile) =>
    diff(" same", `-old ${f.path}`, `+new ${f.path}`),
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("DiffTab", () => {
  it("shows the first file and moves between files with j and k", async () => {
    tab();
    await waitFor(() => expect(opened()).toBe("a.go"));
    expect(screen.getByText("hunk 1/1")).toBeTruthy();
    expect(api.getChanges).toHaveBeenCalledWith(
      "A-1",
      "api",
      { kind: "branch" },
      null,
    );
    press("KeyJ");
    await waitFor(() => expect(opened()).toBe("b/c.go"));
    press("KeyJ");
    press("KeyK", { metaKey: true });
    expect(opened()).toBe("b/c.go");
    press("KeyK");
    await waitFor(() => expect(opened()).toBe("a.go"));
  });

  it("moves between hunks and says which one is on screen", async () => {
    // Places in files outlive the tab: a file no other test has read.
    api.getChanges.mockResolvedValue(changes([file("hunks.go")]));
    api.getFileDiff.mockResolvedValue(diff("-a", " x", "+b", " y", "+c"));
    tab();
    await screen.findByText("hunk 1/3");
    press("BracketRight");
    press("BracketRight");
    press("BracketRight");
    expect(screen.getByText("hunk 3/3")).toBeTruthy();
    press("BracketLeft");
    expect(screen.getByText("hunk 2/3")).toBeTruthy();
  });

  it("keeps the file, scope and folder of vendor after leaving", async () => {
    api.getChanges.mockResolvedValue(
      changes([file("a.go"), file("b.go"), file("vendor/x/v.go")]),
    );
    const first = tab();
    await screen.findByText("b.go");
    expect(screen.queryByText("x/v.go")).toBeNull();
    fireEvent.click(screen.getByText(/vendor\/ · 1 file/));
    fireEvent.click(screen.getByText("x/v.go"));
    pick("What to show", "uncommitted");
    first.unmount();
    tab();
    await waitFor(() => expect(opened()).toBe("vendor/x/v.go"));
    expect(api.getChanges).toHaveBeenLastCalledWith(
      "A-1",
      "api",
      { kind: "uncommitted" },
      null,
    );
  });

  it("asks for a commit and remembers a chosen base", async () => {
    const first = tab();
    await screen.findByText("a.go", { selector: ".review-name" });
    pick("Base branch", "test");
    await waitFor(() => expect(api.getChanges.mock.lastCall?.[3]).toBe("test"));
    pick("What to show", "c".repeat(40));
    await waitFor(() =>
      expect(api.getChanges.mock.lastCall?.[2]).toEqual({
        kind: "commit",
        sha: "c".repeat(40),
      }),
    );
    first.unmount();
    forgetKept();
    tab();
    await waitFor(() =>
      expect(api.getChanges.mock.lastCall?.slice(2)).toEqual([
        { kind: "branch" },
        "test",
      ]),
    );
  });

  it("never shows files of another scope", async () => {
    tab();
    await screen.findByText("a.go", { selector: ".review-name" });
    let answer = (_: Changes) => {};
    api.getChanges.mockReturnValue(
      new Promise<Changes>((r) => {
        answer = r;
      }),
    );
    pick("What to show", "uncommitted");
    expect(screen.queryByText("a.go", { selector: ".review-name" })).toBeNull();
    await act(async () => answer(changes([file("z.go")])));
    await waitFor(() => expect(opened()).toBe("z.go"));
  });

  it("reads the open file again only when it changed", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    tab();
    await waitFor(() => expect(opened()).toBe("a.go"));
    await act(() => vi.advanceTimersByTimeAsync(7_000));
    expect(api.getChanges.mock.calls.length).toBeGreaterThan(2);
    expect(api.getFileDiff).toHaveBeenCalledTimes(1);
    api.getFileDiff.mockResolvedValue(diff("+fresh"));
    api.getChanges.mockResolvedValue(changes([file("a.go", { stamp: "2" })]));
    await act(() => vi.advanceTimersByTimeAsync(3_500));
    expect(await screen.findByText("fresh")).toBeTruthy();
    expect(api.getFileDiff).toHaveBeenCalledTimes(2);
  });

  describe("the line that is read", () => {
    const text = Array.from({ length: 50 }, (_, i) => ` line${i}`);
    const longer = diff("+x", "+y", "+z", "+first", ...text);
    // jsdom has no layout: every row is 10 px high.
    beforeEach(() => {
      vi.spyOn(
        HTMLElement.prototype,
        "getBoundingClientRect",
      ).mockImplementation(function (this: HTMLElement) {
        const box = this.closest(".review-lines");
        const row = this.dataset.row;
        const top = row && box ? Number(row) * 10 - box.scrollTop : 0;
        return { top, height: row ? 10 : 100 } as DOMRect;
      });
      vi.useFakeTimers({ shouldAdvanceTime: true });
      api.getChanges.mockResolvedValue(changes([file("b/c.txt")]));
      api.getFileDiff.mockResolvedValue(diff("+first", ...text));
    });
    afterEach(() => vi.restoreAllMocks());

    const readTo = async (top: number) => {
      await waitFor(() => expect(opened()).toBe("b/c.txt"));
      const box = screen.getByRole("region");
      box.scrollTop = top;
      fireEvent.scroll(box);
      await act(() => vi.advanceTimersByTimeAsync(50));
    };
    const scrolled = () => screen.getByRole("region").scrollTop;

    it("stays while files change, and so does the file", async () => {
      tab();
      await readTo(203);
      api.getFileDiff.mockResolvedValue(longer);
      api.getChanges.mockResolvedValue(
        changes([file("a.go"), file("b/c.txt", { stamp: "2" })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(screen.getByText("z")).toBeTruthy();
      expect(opened()).toBe("b/c.txt");
      expect(scrolled()).toBe(233);
    });

    it("is found again after the tab was left", async () => {
      const first = tab();
      await readTo(203);
      first.unmount();
      api.getFileDiff.mockResolvedValue(longer);
      tab();
      await screen.findByText("z");
      expect(scrolled()).toBe(233);
    });

    it("is followed in the split view when it is edited itself", async () => {
      tab();
      await screen.findByText("line0");
      press("KeyS");
      await readTo(203);
      const edited = [...text];
      edited.splice(19, 1, "-line19", "+other");
      api.getFileDiff.mockResolvedValue(diff("+x", "+y", "+first", ...edited));
      api.getChanges.mockResolvedValue(
        changes([file("b/c.txt", { stamp: "2" })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(screen.getByText("other")).toBeTruthy();
      expect(Math.abs(scrolled() - 223)).toBeLessThanOrEqual(10);
    });
  });

  it("keeps the file that is read when an earlier pick is back", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    tab();
    fireEvent.click(await screen.findByText("c.go"));
    api.getChanges.mockResolvedValue(changes([file("a.go")]));
    await act(() => vi.advanceTimersByTimeAsync(3_500));
    expect(opened()).toBe("a.go");
    api.getChanges.mockResolvedValue(changes([file("a.go"), file("b/c.go")]));
    await act(() => vi.advanceTimersByTimeAsync(3_500));
    expect(screen.getByText("c.go")).toBeTruthy();
    expect(opened()).toBe("a.go");
  });

  it("comes back to the picked file after a scope without it", async () => {
    tab();
    fireEvent.click(await screen.findByText("c.go"));
    await waitFor(() => expect(opened()).toBe("b/c.go"));
    api.getChanges.mockResolvedValue(changes([file("a.go")]));
    pick("What to show", "uncommitted");
    await waitFor(() => expect(opened()).toBe("a.go"));
    api.getChanges.mockResolvedValue(changes([file("a.go"), file("b/c.go")]));
    pick("What to show", "branch");
    await waitFor(() => expect(opened()).toBe("b/c.go"));
  });

  it("reads a file again after a failure", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    api.getFileDiff.mockRejectedValueOnce({ code: "error", message: "busy" });
    tab();
    expect(await screen.findByText("busy")).toBeTruthy();
    await act(() => vi.advanceTimersByTimeAsync(3_500));
    await waitFor(() => expect(opened()).toBe("a.go"));
    expect(screen.queryByText("busy")).toBeNull();
  });

  it("says when the lines are too long to show", async () => {
    api.getFileDiff.mockResolvedValue({
      diff: { hunks: [], cut: true },
      binary: false,
    });
    tab();
    expect(await screen.findByText("Too long to show")).toBeTruthy();
    expect(screen.queryByText(/No changed lines/)).toBeNull();
  });

  it("waits with a large diff and tells a binary file", async () => {
    api.getChanges.mockResolvedValue(
      changes([
        file("big.yaml", { added: 4_000 }),
        file("pic.png", { added: null, removed: null, binary: true }),
      ]),
    );
    api.getFileDiff.mockResolvedValue({ ...diff(), binary: true });
    tab();
    await screen.findByText(/Large diff: 4001 changed lines/);
    expect(api.getFileDiff).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Show"));
    await waitFor(() => expect(api.getFileDiff).toHaveBeenCalled());
    press("KeyJ");
    expect(await screen.findByText("Binary file")).toBeTruthy();
  });

  it("switches the layout and folds unchanged lines", async () => {
    api.getChanges.mockResolvedValue(changes([file("LICENSE")]));
    const same = Array.from({ length: 30 }, (_, i) => ` line ${i}`);
    api.getFileDiff.mockResolvedValue(diff(...same, "-a", "+b"));
    const { container } = render(
      <DiffTab issue={issue} onOpenChat={onOpenChat} />,
    );
    await screen.findByText("line 0");
    press("KeyC");
    expect(screen.queryByText("line 0")).toBeNull();
    expect(screen.getByText("25 unchanged lines")).toBeTruthy();
    expect(container.querySelector(".diff-pair")).toBeNull();
    press("KeyS");
    expect(container.querySelectorAll(".diff-pair")).toHaveLength(6);
  });

  it("explains a missing base and offers one", async () => {
    api.getChanges.mockResolvedValue(
      changes([], { base: null, forked: false, commits: [] }),
    );
    tab();
    expect(await screen.findByText(/No base branch found/)).toBeTruthy();
    pick("Base branch", "test");
    await waitFor(() => expect(api.getChanges.mock.lastCall?.[3]).toBe("test"));
  });

  it("switches repositories, and says when there are none", async () => {
    const first = tab();
    await waitFor(() => expect(opened()).toBe("a.go"));
    pick("Repository", "proto");
    await waitFor(() =>
      expect(api.getChanges.mock.lastCall?.[1]).toBe("proto"),
    );
    first.unmount();
    api.listTaskRepos.mockResolvedValue([]);
    tab();
    expect(await screen.findByText(/No repositories yet/)).toBeTruthy();
  });

  it("shows an error of git", async () => {
    api.getChanges.mockRejectedValue({ code: "error", message: "bad object" });
    tab();
    expect(await screen.findByText("bad object")).toBeTruthy();
  });

  /** The number of the line with this text. */
  const num = (text: string) => {
    const row = [...document.querySelectorAll<HTMLElement>("[data-line]")]
      .filter((r) => r.querySelector(".diff-code")?.textContent === text)
      .at(-1);
    if (!row) throw new Error(`no line ${text}`);
    return row.querySelector(".diff-num") as HTMLElement;
  };
  const drag = (from: string, to = from) => {
    fireEvent.mouseDown(num(from));
    fireEvent.mouseOver(num(to));
    fireEvent.mouseUp(num(to));
  };
  const editor = () =>
    screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Comment" });
  const type = (value: string) =>
    fireEvent.change(editor(), { target: { value } });
  const save = () =>
    fireEvent.keyDown(editor(), { key: "Enter", metaKey: true });
  const button = (name: string | RegExp) =>
    screen.getByRole<HTMLButtonElement>("button", { name });
  const notes = () =>
    screen
      .queryAllByRole("article")
      .map((n) => [
        n.getAttribute("aria-label"),
        n.querySelector(".note-text")?.textContent,
      ]);
  const marked = (mark: string) =>
    [...document.querySelectorAll(`[data-mark="${mark}"] .diff-code`)].map(
      (r) => r.textContent,
    );

  describe("comments", () => {
    beforeEach(() => {
      api.getChanges.mockResolvedValue(changes([file("a.txt")]));
      api.getFileDiff.mockResolvedValue(
        diff(" one", "-two", "+TWO", " three", " four"),
      );
      api.listChats.mockResolvedValue([
        {
          id: "c1",
          title: "Fix it",
          last_activity: null,
          user_messages: 1,
          state: "finished",
        },
      ]);
      api.newChat.mockResolvedValue("c9");
      api.sendChatMessage.mockResolvedValue(undefined);
      dialog.confirmDeleteComments.mockReset().mockResolvedValue(true);
    });
    const write = async (line: string, text: string) => {
      await screen.findByText("one");
      drag(line);
      type(text);
      save();
    };

    it("are written with a click, and edited and deleted", async () => {
      tab();
      await screen.findByText("one");
      drag("three");
      expect(document.activeElement).toBe(editor());
      type("Why?");
      save();
      expect(notes()).toEqual([["Comment, line 3", "Why?"]]);
      expect(marked("noted")).toEqual(["three"]);
      // Under its line.
      const note = screen.getByRole("article");
      expect(note.previousElementSibling?.textContent).toContain("three");
      expect(screen.getByTitle("1 comment")).toBeTruthy();

      fireEvent.click(button("Edit"));
      type("Because");
      fireEvent.click(button("Cancel"));
      expect(notes()[0][1]).toBe("Why?");
      fireEvent.click(button("Edit"));
      type("Because");
      fireEvent.click(button("Save"));
      expect(notes()[0][1]).toBe("Because");
      fireEvent.click(button("Delete"));
      expect(notes()).toEqual([]);
      expect(marked("noted")).toEqual([]);
      expect(screen.queryByText(/Send to chat/)).toBeNull();
    });

    it("take a range picked in either direction", async () => {
      tab();
      await screen.findByText("one");
      fireEvent.mouseDown(num("three"));
      fireEvent.mouseOver(num("two"));
      expect(marked("picked")).toEqual(["two", "TWO", "three"]);
      fireEvent.mouseUp(window);
      expect(marked("picked")).toEqual([]);
      type("All of it");
      save();
      expect(notes()).toEqual([["Comment, lines 2–3", "All of it"]]);
      expect(marked("noted")).toEqual(["two", "TWO", "three"]);
    });

    it("stay on one side in the split view", async () => {
      tab();
      await screen.findByText("one");
      press("KeyS");
      fireEvent.mouseDown(num("two"));
      fireEvent.mouseUp(window);
      type("Keep it");
      save();
      expect(notes()).toEqual([["Comment, old line 2", "Keep it"]]);
      expect(marked("noted")).toEqual(["two"]);
      // The right half; the mouse goes over the left one on the way.
      fireEvent.mouseDown(num("TWO"));
      const left = document.querySelectorAll('[data-side="old"]')[2];
      fireEvent.mouseOver(left);
      fireEvent.mouseUp(window);
      type("New");
      save();
      expect(notes()[1]).toEqual(["Comment, lines 2–3", "New"]);
      expect(marked("noted")).toEqual(["two", "TWO", "three"]);
    });

    it("drop a pick when the lines change under the mouse", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await screen.findByText("one");
      fireEvent.mouseDown(num("three"));
      api.getFileDiff.mockResolvedValue(diff("+zero", " one", " three"));
      api.getChanges.mockResolvedValue(
        changes([file("a.txt", { stamp: "2" })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(screen.getByText("zero")).toBeTruthy();
      fireEvent.mouseUp(window);
      expect(screen.queryByRole("textbox")).toBeNull();
    });

    it("follow their lines, also while one is written", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await write("four", "Saved");
      drag("three");
      type("Half a th");
      const box = editor();
      api.getFileDiff.mockResolvedValue(
        diff("+zero", " one", "-two", "+TWO", " three", " four"),
      );
      api.getChanges.mockResolvedValue(
        changes([file("a.txt", { stamp: "2" })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(notes().map((n) => n[0])).toEqual([
        "Comment, line 4",
        "Comment, line 5",
      ]);
      expect(editor()).toBe(box);
      expect(document.activeElement).toBe(box);
      expect(box.value).toBe("Half a th");

      api.getFileDiff.mockResolvedValue(diff("+other"));
      api.getChanges.mockResolvedValue(
        changes([file("a.txt", { stamp: "3" })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(notes().map((n) => n[0])).toEqual([
        "Comment, These lines are gone, or not shown here",
        "Comment, These lines are gone, or not shown here",
      ]);
      expect(editor()).toBe(box);
      expect(box.value).toBe("Half a th");
    });

    it("keep an unfinished one after a restart", async () => {
      const first = tab();
      await screen.findByText("one");
      drag("three");
      type("Half");
      expect(button(/Send to chat/).disabled).toBe(true);
      first.unmount();
      forgetKept();
      tab();
      await screen.findByText("one");
      expect(editor().value).toBe("Half");
    });

    it("save what is written when another line is picked", async () => {
      tab();
      await screen.findByText("one");
      drag("one");
      type("First");
      drag("four");
      drag("three");
      expect(notes().map((n) => n[0])).toEqual([
        "Comment, line 1",
        "Comment, line 3",
      ]);
      expect(notes()[0][1]).toBe("First");
    });

    it("leave the editor with Escape only when nothing is lost", async () => {
      tab();
      await screen.findByText("one");
      drag("one");
      type("Text");
      // `false`: prevented, so the task stays open.
      expect(fireEvent.keyDown(editor(), { key: "Escape" })).toBe(false);
      expect(editor().value).toBe("Text");
      type("");
      fireEvent.keyDown(editor(), { key: "Escape" });
      expect(screen.queryByRole("textbox")).toBeNull();
      expect(notes()).toEqual([]);
    });

    it("are not folded away", async () => {
      const same = Array.from({ length: 30 }, (_, i) => ` line ${i}`);
      api.getFileDiff.mockResolvedValue(diff(" one", ...same, "+b"));
      tab();
      await write("line 3", "Here");
      press("KeyC");
      expect(screen.getByText("line 3")).toBeTruthy();
      expect(screen.queryByText("line 4")).toBeNull();
      expect(notes()).toEqual([["Comment, line 5", "Here"]]);
    });

    it("of a commit are apart from those of the branch", async () => {
      tab();
      await write("one", "Branch");
      pick("What to show", "uncommitted");
      await screen.findByText("one");
      expect(notes()).toHaveLength(1);
      pick("What to show", "c".repeat(40));
      await screen.findByText("one");
      expect(notes()).toEqual([]);
      await write("three", "Commit");
      expect(notes()).toHaveLength(1);
      // The bar holds both, and leads to the other one.
      fireEvent.click(button("2 comments ▾"));
      fireEvent.click(button(/Branch/));
      await waitFor(() =>
        expect(notes()).toEqual([["Comment, line 1", "Branch"]]),
      );
      expect(screen.getByLabelText("What to show")).toHaveProperty(
        "value",
        "branch",
      );
    });

    it("can be reached when their file has no changes any more", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await write("one", "Lost?");
      api.getChanges.mockResolvedValue(changes([]));
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(notes()).toEqual([]);
      fireEvent.click(button("1 comment ▾"));
      fireEvent.click(button(/Lost\?/));
      expect(
        screen.getByText("a.txt has no changes in this view"),
      ).toBeTruthy();
      expect(notes()[0][1]).toBe("Lost?");
      fireEvent.click(button("Delete"));
      expect(notes()).toEqual([]);
    });

    it("are all deleted only when the user agrees", async () => {
      tab();
      await write("one", "Stay");
      dialog.confirmDeleteComments.mockResolvedValue(false);
      await act(async () => fireEvent.click(button("Delete all")));
      expect(notes()).toHaveLength(1);
      dialog.confirmDeleteComments.mockResolvedValue(true);
      await act(async () => fireEvent.click(button("Delete all")));
      expect(notes()).toHaveLength(0);
    });

    const send = async (to: RegExp) => {
      fireEvent.click(button(/Send to chat/));
      fireEvent.click(await screen.findByRole("button", { name: to }));
    };

    it("go to a chat as one message with today's lines", async () => {
      tab();
      await write("three", "Why?");
      api.getFileDiff.mockResolvedValue(
        diff("+zero", " one", "-two", "+TWO", " three", " four"),
      );
      await send(/Fix it/);
      await waitFor(() => expect(onOpenChat).toHaveBeenCalledWith("c1"));
      const [id, about, text, anyway] = api.sendChatMessage.mock.calls[0];
      expect([id, about, anyway]).toEqual(["c1", issue, false]);
      expect(text).toContain("/wt/A-1");
      expect(text).toContain("api/a.txt:4\n```diff\n three\n```\nWhy?");
      expect(notes()).toEqual([]);
      expect(JSON.stringify(localStorage)).not.toContain("Why?");
    });

    it("go to a new chat", async () => {
      tab();
      await write("three", "Why?");
      await send(/New chat/);
      await waitFor(() => expect(onOpenChat).toHaveBeenCalledWith("c9"));
      expect(api.newChat).toHaveBeenCalledWith("A-1");
      expect(api.sendChatMessage.mock.calls[0][0]).toBe("c9");
    });

    /** The message arrives when the test says so. */
    const slow = () => {
      let arrive = () => {};
      api.sendChatMessage.mockReturnValue(
        new Promise<void>((r) => {
          arrive = r;
        }),
      );
      return () => act(async () => arrive());
    };

    it("made or edited while others are sent stay", async () => {
      const arrive = slow();
      tab();
      await write("three", "Why?");
      await write("four", "Fine");
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      fireEvent.click(screen.getAllByText("Edit")[0]);
      type("Why not?");
      save();
      await write("one", "New");
      await arrive();
      expect(notes().map((n) => n[1])).toEqual(["New", "Why not?"]);
    });

    it("are not sent twice when the tab is left meanwhile", async () => {
      const arrive = slow();
      const first = tab();
      await write("three", "Why?");
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      first.unmount();
      tab();
      expect(
        (await screen.findByText<HTMLButtonElement>("Sending…")).disabled,
      ).toBe(true);
      await arrive();
      expect(notes()).toEqual([]);
      expect(screen.queryByText("Sending…")).toBeNull();
      expect(onOpenChat).not.toHaveBeenCalled();
    });

    it("do not come back through an editor that changed nothing", async () => {
      tab();
      await write("three", "Why?");
      fireEvent.click(button("Edit"));
      await send(/Fix it/);
      await waitFor(() => expect(onOpenChat).toHaveBeenCalled());
      expect(screen.queryByRole("textbox")).toBeNull();
      expect(screen.queryByText("Unfinished comment")).toBeNull();
    });

    it("say when their lines could not be checked", async () => {
      api.getChanges.mockResolvedValue(changes([file("a.txt"), file("b.txt")]));
      tab();
      await write("three", "First");
      press("KeyJ");
      await waitFor(() => expect(opened()).toBe("b.txt"));
      await write("three", "Second");
      api.getFileDiff.mockImplementation(async (_k, _d, _c, f) => {
        if (f.path === "a.txt") throw { code: "error", message: "busy" };
        return diff("+zero", " one", "-two", "+TWO", " three", " four");
      });
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      const text = api.sendChatMessage.mock.calls[0][2];
      expect(text).toContain(
        "a.txt:3 (line numbers from when this was written)",
      );
      expect(text).toContain("b.txt:4\n");
    });

    it("to old uncommitted lines are looked for there first", async () => {
      tab();
      await screen.findByText("one");
      pick("What to show", "uncommitted");
      await write("two", "Why gone?");
      api.getChanges.mockClear();
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      expect(api.getChanges.mock.calls[0][2]).toEqual({ kind: "uncommitted" });
      expect(api.sendChatMessage.mock.calls[0][2]).toContain(
        "api/a.txt (old line 2)\n",
      );
    });

    it("keep the editor when the agent commits its file", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await screen.findByText("one");
      drag("three");
      type("Half a th");
      const poll = async (files: ChangedFile[]) => {
        api.getChanges.mockResolvedValue(changes(files));
        await act(() => vi.advanceTimersByTimeAsync(3_500));
      };
      await poll([file("other.txt")]);
      expect(screen.getByText(/a.txt has no changes/)).toBeTruthy();
      expect(document.activeElement).toBe(editor());
      expect(editor().value).toBe("Half a th");
      await poll([file("a.txt"), file("other.txt")]);
      expect(opened()).toBe("a.txt");
      expect(document.activeElement).toBe(editor());
      await poll([file("other.txt")]);
      save();
      await waitFor(() => expect(opened()).toBe("other.txt"));
      expect(button("1 comment ▾")).toBeTruthy();
    });

    it("keep the editor when the file grows large", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await screen.findByText("one");
      drag("three");
      const box = editor();
      api.getChanges.mockResolvedValue(
        changes([file("a.txt", { stamp: "2", added: 4_000 })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(editor()).toBe(box);
      expect(api.getFileDiff).toHaveBeenCalledTimes(2);
    });

    it("are looked for in the uncommitted changes too", async () => {
      tab();
      await screen.findByText("one");
      pick("What to show", "uncommitted");
      await write("TWO", "Why back?");
      api.getChanges.mockImplementation(async (_k, _d, scope) =>
        changes(scope.kind === "branch" ? [] : [file("a.txt")]),
      );
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      expect(api.sendChatMessage.mock.calls[0][2]).toContain("api/a.txt:2\n");
    });

    it("are not called changed when the file is cut off", async () => {
      tab();
      await write("three", "Why?");
      const cut = diff("+zero");
      cut.diff.cut = true;
      api.getFileDiff.mockResolvedValue(cut);
      await send(/Fix it/);
      await waitFor(() => expect(api.sendChatMessage).toHaveBeenCalled());
      expect(api.sendChatMessage.mock.calls[0][2]).toContain(
        "a.txt:3 (line numbers from when this was written)",
      );
    });

    it("can be reached when their file is binary by now", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      tab();
      await write("three", "Why?");
      api.getFileDiff.mockResolvedValue({ ...diff(), binary: true });
      api.getChanges.mockResolvedValue(
        changes([file("a.txt", { stamp: "2", binary: true })]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(screen.getByText("Binary file")).toBeTruthy();
      expect(notes()[0][1]).toBe("Why?");
    });

    it("of a repository that is gone do not block the others", async () => {
      const first = tab();
      await screen.findByText("one");
      drag("three");
      type("Half");
      first.unmount();
      api.listTaskRepos.mockResolvedValue([repo("proto")]);
      tab();
      fireEvent.click(await screen.findByText("Unfinished comment"));
      expect(button("1 comment ▾")).toBeTruthy();
      expect(button(/Send to chat/).disabled).toBe(false);
    });

    it("stay after a failure", async () => {
      api.sendChatMessage.mockRejectedValue({ code: "error", message: "Dead" });
      tab();
      await write("three", "Why?");
      await send(/Fix it/);
      expect(await screen.findByText("Dead")).toBeTruthy();
      expect(notes()).toHaveLength(1);
      expect(onOpenChat).not.toHaveBeenCalled();
    });

    it("ask before they go to a chat open elsewhere", async () => {
      api.sendChatMessage.mockRejectedValueOnce({
        code: "open_elsewhere",
        message: "This chat is open in a terminal",
      });
      tab();
      await write("three", "Why?");
      await send(/Fix it/);
      await screen.findByText(/open in a terminal/);
      expect(notes()).toHaveLength(1);
      // As the main button: not while a comment is written.
      fireEvent.click(button("Edit"));
      type("Why not?");
      expect(button("Send anyway").disabled).toBe(true);
      const note = screen.getByRole("article");
      fireEvent.click(within(note).getByRole("button", { name: "Cancel" }));
      fireEvent.click(button("Send anyway"));
      await waitFor(() => expect(onOpenChat).toHaveBeenCalledWith("c1"));
      expect(api.sendChatMessage.mock.calls[1][3]).toBe(true);
      expect(notes()).toEqual([]);
    });
  });

  describe("viewed files", () => {
    const box = () => screen.getByRole<HTMLInputElement>("checkbox");
    const poll = async (stamp: string, hash: string) => {
      api.getFileId.mockResolvedValue({ stamp, hash });
      api.getChanges.mockResolvedValue(
        changes([file("a.go", { stamp }), file("b/c.go")]),
      );
      await act(() => vi.advanceTimersByTimeAsync(3_500));
    };
    beforeEach(() => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
    });

    it("are marked with v and stay so after a restart", async () => {
      const first = tab();
      await waitFor(() => expect(opened()).toBe("a.go"));
      expect(screen.getByText("0/2 viewed")).toBeTruthy();
      await act(async () => press("KeyV"));
      expect(screen.getByText("1/2 viewed")).toBeTruthy();
      expect(box().checked).toBe(true);
      first.unmount();
      forgetKept();
      tab();
      await screen.findByText("1/2 viewed");
      await act(async () => fireEvent.click(box()));
      expect(screen.getByText("0/2 viewed")).toBeTruthy();
    });

    it("keep the mark while the content is the same", async () => {
      tab();
      await waitFor(() => expect(opened()).toBe("a.go"));
      await act(async () => press("KeyV"));
      await poll("2", "h1");
      expect(screen.getByText("1/2 viewed")).toBeTruthy();
      await poll("3", "h2");
      expect(screen.getByText("0/2 viewed")).toBeTruthy();
      // Content that is back was not looked at again.
      await poll("4", "h1");
      expect(screen.getByText("0/2 viewed")).toBeTruthy();
    });

    it("do not ask again and again when the answer is newer", async () => {
      tab();
      await waitFor(() => expect(opened()).toBe("a.go"));
      await act(async () => press("KeyV"));
      api.getFileId.mockClear();
      api.getFileId.mockResolvedValue({ stamp: "3", hash: "h1" });
      api.getChanges.mockResolvedValue(changes([file("a.go", { stamp: "2" })]));
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(api.getFileId.mock.calls.length).toBeLessThanOrEqual(3);
    });

    it("ask for the content only when it is needed", async () => {
      tab();
      await waitFor(() => expect(opened()).toBe("a.go"));
      await act(() => vi.advanceTimersByTimeAsync(3_500));
      expect(api.getFileId).not.toHaveBeenCalled();
      await act(async () => press("KeyV"));
      await act(() => vi.advanceTimersByTimeAsync(7_000));
      expect(api.getFileId.mock.calls).toEqual([["A-1", "api", "a.go"]]);
    });

    it("are not marked when they changed right before", async () => {
      api.getFileId.mockResolvedValue({ stamp: "2", hash: "h2" });
      tab();
      await waitFor(() => expect(opened()).toBe("a.go"));
      await act(async () => press("KeyV"));
      await poll("2", "h2");
      expect(screen.getByText("0/2 viewed")).toBeTruthy();
    });
  });

  it("opens a file asked for from a chat, also in vendor", async () => {
    api.getChanges.mockResolvedValue(
      changes([file("a.go"), file("vendor/x/v.go")]),
    );
    showInDiff("A-1", repo("proto"), { kind: "branch" }, "vendor/x/v.go");
    tab();
    await waitFor(() => expect(opened()).toBe("vendor/x/v.go"));
    expect(api.getChanges.mock.lastCall?.[1]).toBe("proto");
    expect(screen.getByText("x/v.go")).toBeTruthy();
    press("KeyK");
    await waitFor(() => expect(opened()).toBe("a.go"));
  });

  it("says when a file asked for has no changes", async () => {
    showInDiff("A-1", repo("api"), { kind: "branch" }, "gone.go");
    tab();
    await screen.findByText("gone.go has no changes in this view");
    expect(screen.queryByRole("region")).toBeNull();
    fireEvent.click(screen.getByText("c.go"));
    await waitFor(() => expect(opened()).toBe("b/c.go"));
    expect(screen.queryByText(/has no changes/)).toBeNull();
  });
});
