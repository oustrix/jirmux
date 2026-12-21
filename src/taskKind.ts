import type { Issue } from "./api";

export type TaskKind = "dev" | "analytics" | "bug" | "other";

type KindFields = Pick<Issue, "summary" | "issue_type">;

export const KIND_LABELS: Record<TaskKind, string> = {
  dev: "Dev",
  analytics: "Analytics",
  bug: "Bug",
  other: "Other",
};

/** The order of the groups in a column. */
const KINDS: TaskKind[] = ["dev", "analytics", "bug", "other"];

const KIND_BY_TYPE = new Map<string, TaskKind>([
  ["change task", "dev"],
  ["process task", "analytics"],
  ["bug", "bug"],
]);

const ANALYTICS_TAG = /\[\s*(аналитика|analytics)\s*\]/i;

/** An analytics tag in the summary wins over the issue type. */
export function taskKind(issue: KindFields): TaskKind {
  if (ANALYTICS_TAG.test(issue.summary)) return "analytics";
  return KIND_BY_TYPE.get(issue.issue_type.trim().toLowerCase()) ?? "other";
}

/** What a task is labelled with: `other` tasks show their Jira type. */
export function kindLabel(issue: KindFields): string {
  const kind = taskKind(issue);
  return (kind === "other" && issue.issue_type.trim()) || KIND_LABELS[kind];
}

/** Non-empty groups; issues keep their order within a group. */
export function groupByKind(
  issues: Issue[],
): { kind: TaskKind; issues: Issue[] }[] {
  return KINDS.map((kind) => ({
    kind,
    issues: issues.filter((i) => taskKind(i) === kind),
  })).filter((g) => g.issues.length > 0);
}
