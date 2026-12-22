import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChangedFile, Changes, FileDiff, TaskRepo } from "../api";

const api = vi.hoisted(() => ({
  listTaskRepos: vi.fn(),
  getChanges: vi.fn(),
  getFileDiff: vi.fn(),
}));
vi.mock("../api", () => api);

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

const opened = () => screen.getByRole("region").getAttribute("aria-label");
const press = (code: string, more = {}) =>
  fireEvent.keyDown(document.body, { code, ...more });
const pick = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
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
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    const first = render(<DiffTab taskKey="A-1" />);
    await screen.findByText("b.go");
    expect(screen.queryByText("x/v.go")).toBeNull();
    fireEvent.click(screen.getByText(/vendor\/ · 1 file/));
    fireEvent.click(screen.getByText("x/v.go"));
    pick("What to show", "uncommitted");
    first.unmount();
    render(<DiffTab taskKey="A-1" />);
    await waitFor(() => expect(opened()).toBe("vendor/x/v.go"));
    expect(api.getChanges).toHaveBeenLastCalledWith(
      "A-1",
      "api",
      { kind: "uncommitted" },
      null,
    );
  });

  it("asks for a commit and remembers a chosen base", async () => {
    const first = render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
    await waitFor(() =>
      expect(api.getChanges.mock.lastCall?.slice(2)).toEqual([
        { kind: "branch" },
        "test",
      ]),
    );
  });

  it("never shows files of another scope", async () => {
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
      render(<DiffTab taskKey="A-1" />);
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
      const first = render(<DiffTab taskKey="A-1" />);
      await readTo(203);
      first.unmount();
      api.getFileDiff.mockResolvedValue(longer);
      render(<DiffTab taskKey="A-1" />);
      await screen.findByText("z");
      expect(scrolled()).toBe(233);
    });

    it("is followed in the split view when it is edited itself", async () => {
      render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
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
    const { container } = render(<DiffTab taskKey="A-1" />);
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
    render(<DiffTab taskKey="A-1" />);
    expect(await screen.findByText(/No base branch found/)).toBeTruthy();
    pick("Base branch", "test");
    await waitFor(() => expect(api.getChanges.mock.lastCall?.[3]).toBe("test"));
  });

  it("switches repositories, and says when there are none", async () => {
    const first = render(<DiffTab taskKey="A-1" />);
    await waitFor(() => expect(opened()).toBe("a.go"));
    pick("Repository", "proto");
    await waitFor(() =>
      expect(api.getChanges.mock.lastCall?.[1]).toBe("proto"),
    );
    first.unmount();
    api.listTaskRepos.mockResolvedValue([]);
    render(<DiffTab taskKey="A-1" />);
    expect(await screen.findByText(/No repositories yet/)).toBeTruthy();
  });

  it("shows an error of git", async () => {
    api.getChanges.mockRejectedValue({ code: "error", message: "bad object" });
    render(<DiffTab taskKey="A-1" />);
    expect(await screen.findByText("bad object")).toBeTruthy();
  });
});
