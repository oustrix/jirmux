import { describe, expect, it } from "vitest";
import { diffLines, isGap } from "./diffRows";
import { colourLines, languageOf, markTokens, tokenLines } from "./highlight";

describe("languageOf", () => {
  it("goes by name and extension", () => {
    expect(languageOf("a/b.go")).toBe("go");
    expect(languageOf("Dockerfile.dev")).toBe("dockerfile");
    expect(languageOf("x/Makefile")).toBe("makefile");
    expect(languageOf("LICENSE")).toBeNull();
    expect(languageOf("a.constructor")).toBeNull();
  });
});

describe("tokenLines", () => {
  it("keeps the text and carries a comment over lines", () => {
    const text = '/* a\n b */\nx := "<&\'>"\n';
    const lines = tokenLines(text, "go");
    expect(lines.map((l) => l.map((t) => t.text).join("")).join("\n")).toBe(
      text,
    );
    expect(lines[1][0].cls).toContain("comment");
  });
});

describe("colourLines", () => {
  it("colours each side by its own text", () => {
    const lines = diffLines({
      cut: false,
      hunks: [
        {
          old_start: 1,
          new_start: 1,
          lines: ["-/*", "-func old() {}", "-*/", "+func now() {}", " var x"],
        },
      ],
    });
    const colours = colourLines(lines, "a.go");
    const cls = lines.map((l) => (isGap(l) ? "" : colours.get(l)?.[0].cls));
    expect(cls[1]).toContain("comment");
    expect(cls[3]).not.toContain("comment");
    expect(cls[4]).toContain("keyword");
  });
  it("leaves an unknown language plain", () => {
    expect(colourLines([], "LICENSE").size).toBe(0);
  });
});

it("markTokens cuts tokens at the spans", () => {
  const tokens = [
    { cls: "k", text: "func" },
    { cls: "", text: " main" },
  ];
  expect(markTokens(tokens, [[2, 6]])).toEqual([
    { cls: "k", text: "fu", marked: false },
    { cls: "k", text: "nc", marked: true },
    { cls: "", text: " m", marked: true },
    { cls: "", text: "ain", marked: false },
  ]);
  const texts = markTokens(tokens, [
    [0, 1],
    [8, 9],
  ]).map((t) => (t.marked ? `[${t.text}]` : t.text));
  expect(texts).toEqual(["[f]", "unc", " mai", "[n]"]);
});
