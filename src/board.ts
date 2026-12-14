import type { Issue } from "./api";

export interface Column {
  status: string;
  issues: Issue[];
}

const CATEGORY_ORDER: Record<string, number> = {
  new: 0,
  indeterminate: 1,
  done: 2,
};

const rank = (category: string) => CATEGORY_ORDER[category] ?? 3;

export function toColumns(issues: Issue[]): Column[] {
  const byStatus = new Map<string, { rank: number; col: Column }>();
  for (const issue of issues) {
    let entry = byStatus.get(issue.status);
    if (!entry) {
      entry = {
        rank: rank(issue.status_category),
        col: { status: issue.status, issues: [] },
      };
      byStatus.set(issue.status, entry);
    }
    entry.col.issues.push(issue);
  }
  // Map keeps first-appearance order; Array.sort is stable.
  return [...byStatus.values()]
    .sort((a, b) => a.rank - b.rank)
    .map((e) => e.col);
}
