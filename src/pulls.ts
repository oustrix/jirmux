import type { RepoPulls, Step, TaskBranch } from "./api";
import { readText, writeText } from "./storedText";

/** As the backend names a branch in `targets` (`pulls::target_key`). */
export const branchKey = (repoPath: string, branch: string) =>
  `${repoPath}\n${branch}`;

const targetsKey = (taskKey: string) => `jirmux.pr-targets:${taskKey}`;

/** Where the user wants the first pull request of a branch to go. */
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

export function writeTarget(taskKey: string, branch: string, to: string): void {
  const all = { ...readTargets(taskKey), [branch]: to };
  writeText(targetsKey(taskKey), JSON.stringify(all));
}

/** Whether a push would bring something to `origin`. A base branch and one
 * without `origin` have no steps. */
export const canPush = (b: TaskBranch) =>
  b.steps.length > 0 &&
  (b.to_push > 0 || (!b.published && b.steps[0].state === "unpushed"));

/** A local branch nobody works on now and `origin` knows nothing about, like
 * a backup before a rebase. */
export const isSpare = (b: TaskBranch) =>
  !b.worktree &&
  !b.published &&
  !b.steps.some((s) => s.state === "done" || s.state === "open");

/** What a chat is asked to do for a step. */
export function pullRequestMessage(
  taskKey: string,
  repo: RepoPulls,
  branch: TaskBranch,
  step: Step,
): string {
  const at = branch.worktree?.path ?? repo.path;
  const promotion = step !== branch.steps[0];
  return [
    `Open a pull request with the Bitbucket MCP server: ${repo.origin ?? repo.name}, from \`${step.from}\` to \`${step.to}\`.`,
    "",
    `- The repository is in ${at}. Both branches are on origin already: do not push, merge or change anything.`,
    `- Look at what it brings: \`git log --no-merges origin/${step.to}..origin/${step.from}\`.`,
    promotion
      ? `- It brings everything that is in \`${step.from}\` and not in \`${step.to}\`, not only ${taskKey}: say so in the description, with the keys of all tasks.`
      : `- It is for ${taskKey}: put the key in the title and say in the description what changes and why.`,
    "- Word the title like the latest pull requests of this repository.",
    "- If there is an open pull request between these branches already, do not create another one.",
    "- Give me the link.",
  ].join("\n");
}
