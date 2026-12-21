import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  getRecent,
  pushRecent,
  sortRepos,
  splitSuggested,
} from "./recentRepos";

const r = (name: string) => ({ name, path: `/r/${name}` });

describe("recentRepos", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });
  });

  it("sortRepos puts recent first and excludes existing", () => {
    const repos = [r("c"), r("a"), r("b"), r("d")];
    const out = sortRepos(repos, ["/r/b", "/r/d"], ["d"]);
    expect(out.map((x) => x.name)).toEqual(["b", "a", "c"]);
  });

  it("pushRecent dedupes and caps at 10", () => {
    for (let i = 0; i < 12; i++) pushRecent(`/p/${i}`);
    pushRecent("/p/5");
    const rec = getRecent();
    expect(rec).toHaveLength(10);
    expect(rec[0]).toBe("/p/5");
    expect(rec.filter((p) => p === "/p/5")).toHaveLength(1);
  });

  it("splitSuggested keeps analysis order and drops unknown names", () => {
    const sorted = [r("a"), r("b"), r("c")];
    const out = splitSuggested(sorted, [
      { name: "c", why: "client" },
      { name: "gone", why: null },
      { name: "a", why: null },
    ]);
    expect(out.suggested).toEqual([
      { ...r("c"), why: "client" },
      { ...r("a"), why: null },
    ]);
    expect(out.rest.map((x) => x.name)).toEqual(["b"]);
  });
});
