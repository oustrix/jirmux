import { describe, expect, it } from "vitest";
import type { ChangedFile, Diff } from "./api";
import {
  byFolder,
  changedWords,
  countChanges,
  diffLines,
  findSpot,
  foldLines,
  isGap,
  type Line,
  pairLines,
  spotAt,
  wordSpans,
} from "./diffRows";

const diff = (...hunks: [number, number, string[]][]): Diff => ({
  hunks: hunks.map(([old_start, new_start, lines]) => ({
    old_start,
    new_start,
    lines,
  })),
  cut: false,
});
const show = (l: Line) =>
  isGap(l) ? `~${l.gap}` : `${l.old ?? ""}:${l.now ?? ""}:${l.text}`;

describe("diffLines", () => {
  it("numbers lines, changes and what is left out between hunks", () => {
    const lines = diffLines(
      diff(
        [3, 3, [" a", "-b", "+B", "+C", " d"]],
        [20, 21, ["-x", "\\ No newline at end of file"]],
      ),
    );
    expect(lines.map(show)).toEqual([
      "~2",
      "3:3:a",
      "4::b",
      ":4:B",
      ":5:C",
      "5:6:d",
      "~14",
      "20::x",
      ":: No newline at end of file",
    ]);
    expect(lines.map((l) => (isGap(l) ? "-" : l.change))).toEqual([
      "-",
      null,
      0,
      0,
      0,
      null,
      "-",
      1,
      1,
    ]);
    expect(countChanges(lines)).toBe(2);
  });
});

describe("foldLines", () => {
  it("keeps lines around changes and adds up what it hides", () => {
    const same = (n: number) => Array.from({ length: n }, () => " s");
    const lines = diffLines(
      diff([11, 11, [...same(6), "+n", ...same(9), "-o"]]),
    );
    const folded = foldLines(lines, 2);
    expect(folded.map((l) => (isGap(l) ? `~${l.gap}` : l.kind))).toEqual([
      "~14",
      "same",
      "same",
      "add",
      "same",
      "same",
      "~5",
      "same",
      "same",
      "del",
    ]);
    // The input is not touched.
    expect(lines[0]).toEqual({ gap: 10 });
  });

  it("keeps the lines it is told to", () => {
    const lines = diffLines(diff([1, 1, ["+n", " a", " b", " c", " d"]]));
    expect(foldLines(lines, 1, new Set([3])).map(show)).toEqual([
      ":1:n",
      "1:2:a",
      "~1",
      "3:4:c",
      "~1",
    ]);
  });
});

describe("what is left out", () => {
  it("does not count a note, nor lines of a file that is gone", () => {
    const end = "\\ No newline at end of file";
    const noted = diffLines(diff([1, 1, ["+a", " b", " c", end]]));
    expect(foldLines(noted, 1).map(show)).toEqual([":1:a", "1:2:b", "~1"]);
    expect(foldLines(noted, 2).map(show)).toHaveLength(3);
    const link = diffLines(diff([1, 0, ["-a", "-b"]], [0, 1, ["+to"]]));
    expect(link.map(show)).toEqual(["1::a", "2::b", ":1:to"]);
  });
});

describe("findSpot", () => {
  const followLine = (old: Line[], now: Line[], at: number) =>
    findSpot(spotAt(old, at), now);
  const of = (...lines: string[]) => diffLines(diff([1, 1, lines]));
  const old = of(" a", " }", " b", "+c", " }", " d");
  it("finds the line again after edits above, below and on both sides", () => {
    expect(followLine(old, of("+n", "+m", ...[" a", " }", " b"]), 2)).toBe(4);
    const both = of("+n", " a", " }", " b", "+c", " }", "+x", " d");
    expect(followLine(old, both, 4)).toBe(5);
    expect(followLine(old, both, 1)).toBe(2);
    expect(followLine(old, old, 4)).toBe(4);
  });
  it("goes by the neighbours when the line itself is edited", () => {
    const body = [" f {", " a", " b", " }", " g {", " c", " d", " }", " h {"];
    const edited = ["+n", "+m", ...body];
    edited.splice(5, 1, "-}", "+})");
    // Removed at 5 and added at 6; the bracket at 11 is another one.
    expect(followLine(of(...body), of(...edited), 3)).toBe(6);
  });
  it("is not drawn to a distant double when a block is rewritten", () => {
    const block = [" if err {", " return err", " }"];
    const text = (from: number) =>
      Array.from({ length: 40 }, (_, i) => ` line ${from + i}`);
    const before = [" x", " y", ...block, ...text(0), ...block, ...text(50)];
    const after = ["+top", ...before];
    after.splice(3, 3, "+one", "+two", "+three");
    const at = followLine(of(...before), of(...after), 3);
    expect(Math.abs(at - 4)).toBeLessThanOrEqual(2);
  });
  it("stays near when the line itself is gone", () => {
    expect(followLine(old, of(" a", " }", " b"), 3)).toBe(2);
  });
});

describe("pairLines", () => {
  it("puts replaced lines side by side", () => {
    const pairs = pairLines(
      diffLines(
        diff([1, 1, [" a", "-b", "-c", "\\ note", "+B", " d", "+e", "\\ end"]]),
      ),
    );
    expect(
      pairs.map((p) => ("gap" in p ? p : [p.left?.text, p.right?.text])),
    ).toEqual([
      ["a", "a"],
      ["b", "B"],
      ["c", undefined],
      [" note", undefined],
      ["d", "d"],
      [undefined, "e"],
      [undefined, " end"],
    ]);
  });
});

describe("changed words", () => {
  it("finds whole words", () => {
    const [old, now] = ["if quota == nil {", "if quotas == nil || x {"];
    const spans = changedWords(old, now);
    const cut = spans?.map((all, i) =>
      all.map(([a, b]) => [old, now][i].slice(a, b)),
    );
    expect(cut).toEqual([["quota"], ["quotas", "|| x "]]);
    expect(changedWords("f(a b)", "f(c d)")).toEqual([[[2, 5]], [[2, 5]]]);
  });
  it("says nothing about lines with little in common", () => {
    expect(changedWords("return nil", "x := compute(a, b)")).toBeNull();
  });
  it("marks only lines that replace one another", () => {
    const lines = diffLines(diff([1, 1, ["-foo(a)", "+foo(b)", "+more"]]));
    expect([...wordSpans(lines).values()]).toEqual([[[4, 5]], [[4, 5]]]);
  });
});

describe("byFolder", () => {
  it("groups by folder, the root first and vendor last", () => {
    const f = (path: string) => ({ path }) as ChangedFile;
    const got = byFolder(
      [
        "b/z.go",
        "vendor/x/1.go",
        "b/a.go",
        "go.mod",
        "vendor/y/2.go",
        "b/c/d.go",
        "vendored/q.go",
        "web/node_modules/m.js",
      ].map(f),
    );
    expect(got.map((d) => [d.dir, ...d.files.map((x) => x.path)])).toEqual([
      ["./", "go.mod"],
      ["b/", "b/a.go", "b/z.go"],
      ["b/c/", "b/c/d.go"],
      ["vendored/", "vendored/q.go"],
      ["vendor/", "vendor/x/1.go", "vendor/y/2.go"],
      ["web/node_modules/", "web/node_modules/m.js"],
    ]);
    expect(got.map((d) => d.foreign)).toEqual([
      false,
      false,
      false,
      false,
      true,
      true,
    ]);
  });
});
