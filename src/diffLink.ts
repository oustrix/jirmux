import { createContext } from "react";
import type { TaskRepo } from "./api";

/** What opens a file of a chat in the Diff tab; null for one that is not in a
 * repository of the task. */
export const DiffLink = createContext<(file: string) => (() => void) | null>(
  () => null,
);

/** `file` is absolute or inside the task's folder, as a chat names it. */
export function fileOf(
  file: string,
  repos: TaskRepo[],
): { repo: TaskRepo; path: string } | null {
  for (const repo of repos)
    for (const folder of [`${repo.dir}/`, `${repo.path}/`])
      if (file.startsWith(folder))
        return { repo, path: file.slice(folder.length) };
  return null;
}
