import { describe, expect, it } from "vitest";
import { diffLines, isGap, type Line } from "./diffRows";
import {
  type Anchor,
  anchorAt,
  type Comment,
  closeEditor,
  locate,
  NO_REVIEW,
  placeOf,
  placeText,
  reviewMessage,
  unsaved,
} from "./review";

const lines = (...all: string[]): Line[] =>
  diffLines({
    hunks: [{ old_start: 1, new_start: 1, lines: all }],
    cut: false,
  });
const at = (all: Line[], from: number, to = from, side?: "old" | "now") =>
  anchorAt(all, { from, to }, side) as Anchor;
/** The texts a comment is on now. */
const on = (a: Anchor, all: Line[]) => {
  const r = locate(a, all);
  return (
    r &&
    all.slice(r.from, r.to + 1).map((l) => (isGap(l) ? "~" : l.kind + l.text))
  );
};

const code = [
  " func first() {",
  "+  check(one)",
  " }",
  " ",
  " func second() {",
  "-  check(two)",
  "+  check(three)",
  " }",
];

describe("locate", () => {
  it("follows lines that moved", () => {
    const all = lines(...code);
    const now = lines("+import x", "+", ...code);
    const a = at(all, 6);
    expect(on(a, now)).toEqual(["add  check(three)"]);
    expect(placeText(placeOf(a, locate(a, now), now))).toBe("line 8");
  });

  it("does not move to another place when the lines are gone", () => {
    const brace = at(lines(...code), 7);
    expect(on(brace, lines(...code))).toEqual(["same}"]);
    const without = lines(...code.slice(0, 4), " func other() {", " }");
    expect(on(brace, without)).toBeNull();
    const edited = [...code];
    edited[1] = "+  check(four)";
    expect(on(at(lines(...code), 1), lines(...edited))).toBeNull();
  });

  it("does not take a common line of another place for its own", () => {
    const block = (name: string) => [
      ` ${name} := load${name}()`,
      " if err != nil {",
      `   return fail${name}`,
      " }",
    ];
    const all = lines(...block("Alpha"), ...block("Beta"));
    expect(on(at(all, 1), lines(...block("Beta")))).toBeNull();
    expect(locate(at(all, 5), lines(...block("Beta")))).toEqual({
      from: 1,
      to: 1,
    });
  });

  it("finds a unique line whose surroundings are all new", () => {
    const a = at(lines(...code), 1);
    expect(on(a, lines("+package y", "+  check(one)", "+var z"))).toEqual([
      "add  check(one)",
    ]);
  });

  it("finds an added line where it is unchanged, and the reverse", () => {
    const branch = lines(...code);
    const committed = lines(
      ...code.filter((l) => l[0] !== "-").map((l) => ` ${l.slice(1)}`),
    );
    expect(on(at(branch, 6), committed)).toEqual(["same  check(three)"]);
    expect(on(at(committed, 5), branch)).toEqual(["add  check(three)"]);
  });

  it("keeps removed lines in a mixed range while they are shown", () => {
    const branch = lines(...code);
    const a = at(branch, 5, 6);
    expect(on(a, branch)).toEqual(["del  check(two)", "add  check(three)"]);
    expect(on(a, lines(...code.filter((l) => l[0] !== "-")))).toEqual([
      "add  check(three)",
    ]);
  });

  it("finds a removed line only in the old file", () => {
    const all = lines(...code);
    const a = at(all, 5);
    expect(on(a, all)).toEqual(["del  check(two)"]);
    expect(placeText(placeOf(a, locate(a, all), all))).toBe("removed line 5");
    expect(on(a, lines(...code.filter((l) => l[0] !== "-")))).toBeNull();
  });

  it("takes one side of a range in the split view", () => {
    const all = lines(...code);
    expect(at(all, 4, 7, "old").lines.map((l) => l.mark)).toEqual([
      " ",
      "-",
      " ",
    ]);
    expect(at(all, 5, 5, "now")).toBeNull();
  });

  it("has nothing to stand on in a note or an empty file", () => {
    const all = lines("+x", "\\ No newline at end of file");
    expect(anchorAt(all, { from: 1, to: 1 })).toBeNull();
    expect(locate(at(all, 0), [])).toBeNull();
  });
});

const comment = (over: Partial<Comment> = {}): Comment => ({
  id: "1",
  dir: "api",
  commit: null,
  path: "a.go",
  text: "Why?",
  ...at(lines(...code), 6),
  ...over,
});
const note = (over: Partial<Comment> = {}, gone = false) => {
  const c = comment(over);
  return { comment: c, place: placeOf(c, null, []), gone };
};

describe("reviewMessage", () => {
  it("puts the comments in order, with file, lines and code", () => {
    const text = reviewMessage(
      [
        note({ dir: "proto", path: "b.go", commit: "abcdef0123" }, true),
        note(),
        note({ text: "Gone?", ...at(lines(...code), 5) }),
      ],
      "/wt/A-1",
    );
    expect(text).toBe(
      [
        "Review comments on the code. The paths are from /wt/A-1.",
        "",
        "1. api/a.go (removed line 5)\n```diff\n-  check(two)\n```\nGone?",
        "",
        "2. api/a.go:6\n```diff\n+  check(three)\n```\nWhy?",
        "",
        "3. proto/b.go:6 (in commit abcdef01, these lines are different by now)\n```diff\n+  check(three)\n```\nWhy?",
      ].join("\n"),
    );
  });

  it("fences code that has a fence, and shortens a long range", () => {
    const text = reviewMessage([note(at(lines("+````md", "+x"), 0, 1))], "/w");
    expect(text).toContain("`````diff\n+````md\n+x\n`````");
    const many = lines(...Array.from({ length: 21 }, (_, i) => `+line ${i}`));
    const long = reviewMessage([note(at(many, 0, 20))], "/w");
    expect(long).toContain("a.go:1-21");
    expect(long).toContain("(and 1 more line)");
    expect(long).not.toContain("line 20");
  });
});

describe("closeEditor", () => {
  it("adds, replaces and drops", () => {
    const added = closeEditor({ ...NO_REVIEW, draft: comment() });
    expect(added.comments).toEqual([comment()]);
    const editing = { ...added, draft: comment({ text: " Because \n" }) };
    expect(unsaved(editing)).toBe(true);
    expect(closeEditor(editing).comments.map((c) => c.text)).toEqual([
      "Because",
    ]);
    const emptied = { ...added, draft: comment({ text: " " }) };
    expect(unsaved(emptied)).toBe(false);
    expect(closeEditor(emptied)).toEqual(added);
  });
});
