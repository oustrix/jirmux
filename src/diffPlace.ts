import type { Scope, TaskRepo } from "./api";
import { readText, writeText } from "./storedText";
import { keep } from "./useKept";

/** Where `useKept` keeps what the Diff tab shows. */
export const repoKey = (taskKey: string) => `diff-repo:${taskKey}`;
export const scopeKey = (repoPath: string) => `diff-scope:${repoPath}`;
export const pickedKey = (repoPath: string) => `diff-file:${repoPath}`;
export const openedKey = (repoPath: string) => `diff-opened:${repoPath}`;
export const foldersKey = (repoPath: string) => `diff-folders:${repoPath}`;
/** The file asked for from elsewhere: said when it is not among the changes. */
export const wantedKey = (repoPath: string) => `diff-wanted:${repoPath}`;
/** The comment to scroll to, by id. */
export const noteKey = (taskKey: string) => `diff-note:${taskKey}`;

const baseKey = (repoPath: string) => `jirmux.diff.base:${repoPath}`;
/** The user's choice of the base branch. */
export const readBase = (repoPath: string) => readText(baseKey(repoPath));
export const writeBase = (repoPath: string, name: string) =>
  writeText(baseKey(repoPath), name);

/** Makes the Diff tab show the whole branch of a worktree. */
export function showBranchInDiff(taskKey: string, repo: TaskRepo): void {
  keep(repoKey(taskKey), repo.dir);
  keep(scopeKey(repo.path), { kind: "branch" } satisfies Scope);
  keep(wantedKey(repo.path), null);
  keep(noteKey(taskKey), null);
}

/** Makes the Diff tab show a file, also when it is opened later. */
export function showInDiff(
  taskKey: string,
  repo: TaskRepo,
  scope: Scope,
  path: string,
  noteId: string | null = null,
): void {
  keep(repoKey(taskKey), repo.dir);
  keep(scopeKey(repo.path), scope);
  keep(pickedKey(repo.path), path);
  keep(openedKey(repo.path), null);
  keep(wantedKey(repo.path), path);
  keep(noteKey(taskKey), noteId);
}
