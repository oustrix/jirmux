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

const categoryRank = (category: string) => CATEGORY_ORDER[category] ?? 3;

/** Position of a status in `order`: an exact (case-insensitive) name wins,
 * then the first entry it contains; unmatched statuses go after all entries. */
export function orderRank(status: string, order: string[]): number {
  const name = status.toLowerCase();
  const patterns = order.map((p) => p.trim().toLowerCase());
  const exact = patterns.indexOf(name);
  if (exact !== -1) return exact;
  const partial = patterns.findIndex((p) => p !== "" && name.includes(p));
  return partial === -1 ? patterns.length : partial;
}

/** Columns by Jira status category, then by `order` (Config::status_order),
 * then by first appearance in the rank-sorted issues. */
export function toColumns(issues: Issue[], order: string[] = []): Column[] {
  const byStatus = new Map<
    string,
    { category: number; order: number; col: Column }
  >();
  for (const issue of issues) {
    let entry = byStatus.get(issue.status);
    if (!entry) {
      entry = {
        category: categoryRank(issue.status_category),
        order: orderRank(issue.status, order),
        col: { status: issue.status, issues: [] },
      };
      byStatus.set(issue.status, entry);
    }
    entry.col.issues.push(issue);
  }
  // Map keeps first-appearance order; Array.sort is stable.
  return [...byStatus.values()]
    .sort((a, b) => a.category - b.category || a.order - b.order)
    .map((e) => e.col);
}
