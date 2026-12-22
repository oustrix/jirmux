import { describe, expect, it } from "vitest";
import { findCommands, slashQuery } from "./slash";

const command = (name: string, aliases: string[] = []) => ({
  name,
  aliases,
  description: "",
  hint: "",
});

describe("slashQuery", () => {
  it("is there only while the name is typed", () => {
    expect(slashQuery("/")).toBe("");
    expect(slashQuery("/rev")).toBe("rev");
    for (const text of [
      "",
      "rev",
      "/rev ",
      "/rev all",
      "/rev\n",
      " /rev",
      "a /rev",
    ])
      expect(slashQuery(text)).toBeNull();
  });
});

describe("findCommands", () => {
  const all = [
    command("superpowers:brainstorming", ["brainstorming"]),
    command("run-skill-generator"),
    command("code-review", ["review"]),
    command("security-review"),
    command("preview"),
    command("revmux:revmux", ["revmux"]),
    command("run"),
  ];
  const names = (q: string) => findCommands(all, q).map((c) => c.name);

  it("keeps the order without a query", () => {
    expect(names("")).toEqual(all.map((c) => c.name));
  });

  it("puts the closest first", () => {
    expect(names("run")).toEqual(["run", "run-skill-generator"]);
    expect(names("rev")).toEqual([
      "code-review",
      "revmux:revmux",
      "security-review",
      "preview",
    ]);
    expect(names("review")[0]).toBe("code-review");
  });

  it("finds by a part of the name, in any case", () => {
    expect(names("Brain")).toEqual(["superpowers:brainstorming"]);
    expect(names("skill-gen")).toEqual(["run-skill-generator"]);
    expect(names("Users/x")).toEqual([]);
  });
});
