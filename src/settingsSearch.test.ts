import { describe, expect, it } from "vitest";
import { searchSettings } from "./settingsSearch";

describe("searchSettings", () => {
  it("matches keywords to their section and row", () => {
    const r = searchSettings("cert");
    expect([...r.sections]).toEqual(["jira", "bitbucket"]);
    expect(r.rows.has("jira.tls")).toBe(true);
  });

  it("is case-insensitive", () => {
    expect([...searchSettings("PROXY").sections]).toEqual(["agent"]);
  });

  it("matches the board column order", () => {
    expect([...searchSettings("order").sections]).toEqual(["board"]);
  });

  it("returns nothing for unknown text", () => {
    const r = searchSettings("zzz");
    expect(r.sections.size).toBe(0);
    expect(r.rows.size).toBe(0);
  });

  it("returns every section and no rows for an empty query", () => {
    for (const q of ["", "   "]) {
      const r = searchSettings(q);
      expect([...r.sections].sort()).toEqual([
        "about",
        "agent",
        "bitbucket",
        "board",
        "jira",
        "repos",
      ]);
      expect(r.rows.size).toBe(0);
    }
  });
});
