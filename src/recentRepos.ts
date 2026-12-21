import type { Repo, RepoMeta } from "./api";
import { readList, writeList } from "./storedList";

const KEY = "jirmux.recentRepos";
const MAX = 10;

export function getRecent(): string[] {
  return readList(KEY);
}

export function pushRecent(path: string): void {
  writeList(
    KEY,
    [path, ...getRecent().filter((p) => p !== path)].slice(0, MAX),
  );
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

export type Suggestion = Pick<RepoMeta, "name" | "why">;

type SuggestedRepo = Repo & Pick<RepoMeta, "why">;

// Pulls the suggested repos out of `sorted`, in suggestion order; a suggestion
// naming a repo not in `sorted` (gone, excluded or filtered out) is dropped.
export function splitSuggested(
  sorted: Repo[],
  suggestions: Suggestion[],
): { suggested: SuggestedRepo[]; rest: Repo[] } {
  const suggested: SuggestedRepo[] = [];
  const taken = new Set<string>();
  for (const s of suggestions) {
    const r = sorted.find((x) => x.name === s.name);
    if (!r || taken.has(r.path)) continue;
    taken.add(r.path);
    suggested.push({ ...r, why: s.why });
  }
  return { suggested, rest: sorted.filter((r) => !taken.has(r.path)) };
}
