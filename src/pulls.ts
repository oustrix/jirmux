import type { TaskBranch } from "./api";
import { readText, writeText } from "./storedText";

const targetsKey = (taskKey: string) => `jirmux.pr-targets:${taskKey}`;

/** Where the user wants the first pull request of a branch to go, by its id. */
export function readTargets(taskKey: string): Record<string, string> {
  try {
    const stored: unknown = JSON.parse(readText(targetsKey(taskKey)) ?? "{}");
    if (!stored || typeof stored !== "object") return {};
    return Object.fromEntries(
      Object.entries(stored).filter(([, to]) => typeof to === "string"),
    );
  } catch {
    return {};
  }
}

export function writeTarget(taskKey: string, id: string, to: string): void {
  const all = { ...readTargets(taskKey), [id]: to };
  writeText(targetsKey(taskKey), JSON.stringify(all));
}

/** A local branch nobody works on now and `origin` knows nothing about, like
 * a backup before a rebase. */
export const isSpare = (b: TaskBranch) =>
  !b.worktree &&
  !b.published &&
  !b.steps.some((s) => s.state === "done" || s.state === "open");
