import {
  type Changes,
  getChanges,
  getFileDiff,
  type Scope,
  type TaskRepo,
} from "./api";
import { readBase } from "./diffPlace";
import { diffLines, isGap, type Line } from "./diffRows";
import { type Comment, locate, type Note, placeOf } from "./review";

const BRANCH: Scope = { kind: "branch" };
const UNCOMMITTED: Scope = { kind: "uncommitted" };

/** The changes the comment was made on. */
export const scopeOf = (c: Comment): Scope =>
  c.commit
    ? { kind: "commit", sha: c.commit }
    : c.uncommitted
      ? UNCOMMITTED
      : BRANCH;

const asWritten = (comment: Comment, state: Note["state"]): Note => ({
  comment,
  place: placeOf(comment, null, []),
  state,
});

/**
 * The comments with their lines as they are now: the agent may have moved
 * those of files that are not open. What cannot be read says so.
 */
export function currentNotes(
  taskKey: string,
  repos: TaskRepo[],
  comments: Comment[],
): Promise<Note[]> {
  // Each list of changes and each file is asked for once.
  const asked = new Map<string, Promise<unknown>>();
  const once = <T>(about: unknown[], ask: () => Promise<T>): Promise<T> => {
    const key = JSON.stringify(about);
    const answer = (asked.get(key) as Promise<T> | undefined) ?? ask();
    asked.set(key, answer);
    return answer;
  };
  const linesOf = async (
    repo: TaskRepo,
    scope: Scope,
    path: string,
  ): Promise<{ lines: Line[]; partial: boolean } | null> => {
    const changes: Changes = await once([repo.dir, scope], () =>
      getChanges(taskKey, repo.dir, scope, readBase(repo.path)),
    );
    const file = changes.files.find((f) => f.path === path);
    if (!file && changes.cut) throw new Error("not in the list");
    if (!file) return null;
    return once([repo.dir, scope, path], async () => {
      const { diff } = await getFileDiff(taskKey, repo.dir, changes, file);
      const lines = diffLines(diff);
      // Of a very large file not all lines come.
      return { lines, partial: diff.cut || lines.some(isGap) };
    });
  };
  const find = async (comment: Comment): Promise<Note> => {
    const repo = repos.find((r) => r.dir === comment.dir);
    if (!repo) return asWritten(comment, "unchecked");
    // Both show the files on disk, but not always the same ones.
    const other = comment.uncommitted ? BRANCH : UNCOMMITTED;
    const scopes = comment.commit
      ? [scopeOf(comment)]
      : [scopeOf(comment), other];
    let partial = false;
    try {
      for (const scope of scopes) {
        const all = await linesOf(repo, scope, comment.path);
        if (!all) continue;
        const range = locate(comment, all.lines);
        if (range)
          return {
            comment,
            place: placeOf(comment, range, all.lines),
            state: "found",
          };
        partial ||= all.partial;
      }
      return asWritten(comment, partial ? "unchecked" : "gone");
    } catch {
      return asWritten(comment, "unchecked");
    }
  };
  return Promise.all(comments.map(find));
}
