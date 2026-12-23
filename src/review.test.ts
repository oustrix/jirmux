import { describe, expect, it } from "vitest";
import { diffLines, isGap, type Line } from "./diffRows";
import {
  type Anchor,
  anchorAt,
  type Comment,
  closeEditor,
  linesIn,
  locate,
  NO_REVIEW,
  type Note,
  placeOf,
  placeText,
  type Range,
  removeComments,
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
    const later = lines(" x := 1", ...block("Alpha"), ...block("Beta"));
    expect(locate(at(all, 5), later)).toEqual({ from: 6, to: 6 });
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
    expect(placeText(placeOf(a, locate(a, all), all))).toBe("old line 5");
    expect(on(a, lines(...code.filter((l) => l[0] !== "-")))).toBeNull();
  });

  it("takes one side of a range in the split view", () => {
    const all = lines(...code);
    const a = at(all, 4, 7, "old");
    expect(a.lines.map((l) => l.mark)).toEqual([" ", "-", " "]);
    const range = locate(a, all) as Range;
    expect(range).toEqual({ from: 4, to: 7 });
    // Not the line that was added between them.
    expect(linesIn(a, range, all)).toEqual([4, 5, 7]);
    expect(placeText(placeOf(a, range, all))).toBe("old lines 4–6");
    expect(at(all, 5, 5, "now")).toBeNull();
  });

  describe("among blocks that are alike", () => {
    const names = ["alpha", "beta", "gamma", "delta"];
    const file = (body: (name: string) => string[]) => [
      " func all() error {",
      ...names.flatMap(body),
      " return nil",
      " }",
    ];
    const block = (name: string) => [
      ` ${name}, err := load${name}()`,
      " if err != nil {",
      " return err",
      " }",
    ];
    const all = lines(...file(block));
    const returns = names.map((_, i) => 3 + 4 * i);

    it("finds each one, also when lines come beside it", () => {
      for (const [i, line] of returns.entries()) {
        expect(locate(at(all, line), all)).toEqual({ from: line, to: line });
        const name = names[i];
        const more = lines(
          ...file((n) =>
            n === name ? block(n).toSpliced(2, 0, " log(err)") : block(n),
          ),
        );
        expect(locate(at(all, line), more)?.from).toBe(line + 1);
      }
    });

    it("does not go to a twin when its own line is edited or deleted", () => {
      for (const [i, line] of returns.entries()) {
        const change = (to: string[]) =>
          lines(...file((n) => (n === names[i] ? to : block(n))));
        const edited = block(names[i]).with(2, " return wrap(err)");
        expect(locate(at(all, line), change(edited))).toBeNull();
        expect(locate(at(all, line - 1, line + 1), change(edited))).toBeNull();
        expect(locate(at(all, line), change([]))).toBeNull();
      }
    });
  });

  it("counts places that nothing tells apart", () => {
    const braces = lines(" func a() {", ...Array(9).fill(" }"));
    const a = at(braces, 5);
    expect(locate(a, braces)).toEqual({ from: 5, to: 5 });
    expect(locate(a, lines(" func other() {", " y()", " }"))).toBeNull();
    expect(locate(at(braces, 9), lines(" func b() {", " }"))).toBeNull();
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
const note = (over: Partial<Comment> = {}, state: Note["state"] = "found") => {
  const c = comment(over);
  return { comment: c, place: placeOf(c, null, []), state };
};

describe("reviewMessage", () => {
  it("puts the comments in order, with file, lines and code", () => {
    const text = reviewMessage(
      [
        note({ dir: "proto", path: "b.go", commit: "abcdef0123" }, "gone"),
        note(),
        note({ text: "Gone?", ...at(lines(...code), 5) }),
      ],
      "/wt/A-1",
    );
    expect(text).toBe(
      [
        "Review comments on the code. The paths are from /wt/A-1.",
        "",
        "1. api/a.go (old line 5)\n```diff\n-  check(two)\n```\nGone?",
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

describe("removeComments", () => {
  it("keeps what was edited since", () => {
    const [sent, other] = [comment(), comment({ id: "2" })];
    const edited = { ...sent, text: "Because" };
    const all = { ...NO_REVIEW, comments: [sent, other] };
    expect(removeComments(all, [sent]).comments).toEqual([other]);
    const changed = { ...NO_REVIEW, comments: [edited] };
    expect(removeComments(changed, [sent])).toEqual(changed);
    // Of open editors only one that changed nothing goes too.
    expect(removeComments({ ...all, draft: sent }, [sent]).draft).toBeNull();
    expect(removeComments({ ...all, draft: edited }, [sent]).draft).toBe(
      edited,
    );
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
