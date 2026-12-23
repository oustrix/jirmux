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

  it("finds a unique line when one side of it was edited", () => {
    const a = at(lines(...code), 1);
    const kept = [...code.slice(0, 2), " print(x)", ...code.slice(6)];
    expect(on(a, lines(...kept))).toEqual(["add  check(one)"]);
    // All new around it: it may be another one.
    expect(on(a, lines("+package y", "+  check(one)", "+var z"))).toBeNull();
  });

  it("does not take a new copy for a unique line that was edited", () => {
    const save = [" func save() {", "   return err", " }"];
    const a = at(lines(...save), 1);
    const load = [" func load() {", "   return err", " }"];
    const wrapped = save.with(1, "   return wrap(err)");
    expect(on(a, lines(...wrapped, ...load))).toBeNull();
    expect(on(a, lines(...load, ...wrapped))).toBeNull();
    const next = [" func next() {", " }"];
    expect(
      on(at(lines(...save, ...next), 1), lines(...wrapped, ...load, ...next)),
    ).toBeNull();
    expect(on(a, lines(...load, ...save))).toEqual(["same  return err"]);
    const check = [" a, err := f()", " if err != nil {", "   return err", " }"];
    const more = [" b, err := g()", ...check.slice(1)];
    expect(
      on(
        at(lines(...check), 2),
        lines(...check.with(2, "   return w(err)"), ...more),
      ),
    ).toBeNull();
  });

  it("does not take the next step of flat code for an edited one", () => {
    const step = (what: string, count: number) => [
      ` click("${what}")`,
      ` expect(notes()).toHaveLength(${count})`,
    ];
    const last = step("Delete", 0);
    for (const rest of [last, [...last, ...step("Save", 1)]]) {
      const a = at(lines(...step("Save all", 1), ...rest), 1);
      const now = [...step("Save all", 2), ...step("Undo", 1), ...rest];
      expect(on(a, lines(...now))).toBeNull();
      now[0] = ' click("Save it")';
      expect(on(a, lines(...now))).toBeNull();
    }
  });

  it("is not misled by a new check like the only one there was", () => {
    const check = (call: string) => [
      `   err := ${call}`,
      "   if err != nil {",
      "     return err",
      "   }",
    ];
    const save = (...body: string[]) => [
      " func Save() error {",
      ...body,
      '   log.Print("saved")',
      " }",
    ];
    const remove = [" func Remove() error {", ...check("os.Remove(p)"), " }"];
    const short = [
      "   if err := os.WriteFile(p); err != nil {",
      '     return fmt.Errorf("save: %w", err)',
      "   }",
    ];
    const old = lines(...save(...check("os.WriteFile(p)")));
    const a = at(old, 3);
    expect(on(a, old)).toEqual(["same    return err"]);
    for (const now of [
      save(...check("os.MkdirAll(d)"), ...short),
      [...remove, ...save(...short)],
      [...save(...short).with(4, "   done()"), ...remove],
    ])
      expect(on(a, lines(...now))).toBeNull();
  });

  it("follows the first and the last line of a file", () => {
    const text = Array.from({ length: 60 }, (_, i) => ` line ${i}`);
    text[59] = " }";
    const all = lines(...text, " }");
    const now = lines(...text.with(50, " other"), " }");
    for (const [from, to] of [
      [0, 0],
      [0, 4],
      [1, 1],
      [60, 60],
    ])
      expect(locate(at(all, from, to), now)).toEqual({ from, to });
  });

  it("follows a unique last line when much is added after it", () => {
    const more = Array.from({ length: 30 }, (_, i) => `+more${i}()`);
    const a = at(lines(...code), 6);
    expect(on(a, lines(...code, ...more))).toEqual(["add  check(three)"]);
  });

  it("ends a range at lines that are not shown", () => {
    const all = diffLines({
      hunks: [
        { old_start: 1, new_start: 1, lines: ["+a", " b"] },
        { old_start: 50, new_start: 51, lines: [" y", "+z"] },
      ],
      cut: false,
    });
    const a = at(all, 1, 4);
    expect(a.lines.map((l) => l.text)).toEqual(["b"]);
    expect(locate(a, all)).toEqual({ from: 1, to: 1 });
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
      "   return err",
      " }",
    ];
    const all = lines(...file(block));
    const returns = names.map((_, i) => 3 + 4 * i);

    it("finds each one, also when lines come after it", () => {
      for (const [i, line] of returns.entries()) {
        expect(locate(at(all, line), all)).toEqual({ from: line, to: line });
        const name = names[i];
        const more = lines(
          ...file((n) =>
            n === name ? block(n).toSpliced(3, 0, "   log(err)") : block(n),
          ),
        );
        expect(locate(at(all, line), more)?.from).toBe(line);
      }
    });

    it("does not go to a twin when its own line is edited or deleted", () => {
      for (const [i, line] of returns.entries()) {
        const change = (to: string[]) =>
          lines(...file((n) => (n === names[i] ? to : block(n))));
        const edited = block(names[i]).with(2, "   return wrap(err)");
        expect(locate(at(all, line), change(edited))).toBeNull();
        expect(locate(at(all, line - 1, line + 1), change(edited))).toBeNull();
        expect(locate(at(all, line), change([]))).toBeNull();
      }
    });

    it("does not go to one that was added", () => {
      const right = (a: Anchor, now: Line[], line: number | null) => {
        const found = locate(a, now)?.from ?? null;
        // Gone is allowed, another place never is.
        if (found !== null) expect(found).toBe(line);
      };
      const added = block("eps");
      for (const [i, line] of returns.entries())
        for (const [from, to] of [
          [line, line],
          [line - 1, line + 1],
        ])
          for (let where = 0; where <= names.length; where++)
            for (const own of [
              block(names[i]),
              block(names[i]).with(2, "   return wrap(err)"),
              [],
            ]) {
              const blocks = names.map((n) =>
                n === names[i] ? own : block(n),
              );
              blocks.splice(where, 0, added);
              const now = lines(
                " func all() error {",
                ...blocks.flat(),
                " return nil",
                " }",
              );
              const text = own[2] === "   return err";
              const moved = where <= i ? added.length : 0;
              right(at(all, from, to), now, text ? from + moved : null);
            }
    });

    it("does not go to a new entry of a table", () => {
      const entry = (name: string) => [
        "  {",
        `   name: "${name}",`,
        ...Array.from({ length: 6 }, (_, i) => `   arg${i}: ${i},`),
        "   want: true,",
        "  },",
      ];
      const table = (...all: string[]) =>
        lines(
          " tests := []test{",
          ...all.flatMap(entry),
          " }",
          " for _, tt := range tests {",
        );
      expect(locate(at(table("a", "b"), 19), table("a", "b", "c"))).toBeNull();
      expect(locate(at(table("a"), 9), table("a", "b"))).toBeNull();
      expect(locate(at(table("a", "b"), 9), table("a", "b", "c"))?.from).toBe(
        9,
      );
      expect(locate(at(table("a", "b"), 9), table("z", "a", "b"))?.from).toBe(
        19,
      );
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
