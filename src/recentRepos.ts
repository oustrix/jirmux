import type { Repo } from "./api";

const KEY = "jirmux.recentRepos";
const MAX = 10;

export function getRecent(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function pushRecent(path: string): void {
  const next = [path, ...getRecent().filter((p) => p !== path)].slice(0, MAX);
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // storage unavailable: recents are best-effort
  }
}

// `recent` holds repo paths (a repo name is matched too); `exclude` holds repo names.
export function sortRepos(
  repos: Repo[],
  recent: string[],
  exclude: string[],
): Repo[] {
  const skip = new Set(exclude);
  const rank = (r: Repo) => {
    const i = recent.findIndex((p) => p === r.path || p === r.name);
    return i < 0 ? Infinity : i;
  };
  return repos
    .filter((r) => !skip.has(r.name))
    .sort((a, b) => {
      const ra = rank(a);
      const rb = rank(b);
      if (ra !== rb) return ra < rb ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
}
