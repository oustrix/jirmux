import type { Issue, TaskKind } from "./api";

export const KIND_LABELS: Record<TaskKind, string> = {
  dev: "Dev",
  analytics: "Analytics",
  bug: "Bug",
  other: "Other",
};

/** The order of the groups in a column. */
const KINDS: TaskKind[] = ["dev", "analytics", "bug", "other"];

/** What a task is labelled with: `other` tasks show their Jira type. */
export function kindLabel(issue: Issue): string {
  const { kind } = issue;
  return (kind === "other" && issue.issue_type.trim()) || KIND_LABELS[kind];
}

/** Non-empty groups; issues keep their order within a group. */
export function groupByKind(
  issues: Issue[],
): { kind: TaskKind; issues: Issue[] }[] {
  return KINDS.map((kind) => ({
    kind,
    issues: issues.filter((i) => i.kind === kind),
  })).filter((g) => g.issues.length > 0);
}
