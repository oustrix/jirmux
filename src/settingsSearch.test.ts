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

  it("finds the agents, their settings apart from Claude Code's", () => {
    const r = searchSettings("architect");
    expect(r.sections.has("agents")).toBe(true);
    expect(r.rows.has("agents.list")).toBe(true);
    expect([...searchSettings("env").sections]).toEqual(["agent"]);
    expect([...searchSettings("by itself").sections]).toEqual(["pipeline"]);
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
        "agents",
        "bitbucket",
        "board",
        "jira",
        "pipeline",
        "repos",
      ]);
      expect(r.rows.size).toBe(0);
    }
  });
});
