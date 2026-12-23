import {
  type Changes,
  getChanges,
  getFileDiff,
  type Scope,
  type TaskRepo,
} from "./api";
import { readBase } from "./diffPlace";
import { diffLines, type Line } from "./diffRows";
import { type Comment, locate, type Note, placeOf } from "./review";

const BRANCH: Scope = { kind: "branch" };

/** The changes the comment was made on. */
export const scopeOf = (c: Comment): Scope =>
  c.commit
    ? { kind: "commit", sha: c.commit }
    : c.uncommitted
      ? { kind: "uncommitted" }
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
  ): Promise<Line[] | null> => {
    const changes: Changes = await once([repo.dir, scope], () =>
      getChanges(taskKey, repo.dir, scope, readBase(repo.path)),
    );
    const file = changes.files.find((f) => f.path === path);
    if (!file && changes.cut) throw new Error("not in the list");
    if (!file) return null;
    return once([repo.dir, scope, path], async () =>
      diffLines((await getFileDiff(taskKey, repo.dir, changes, file)).diff),
    );
  };
  const find = async (comment: Comment): Promise<Note> => {
    const repo = repos.find((r) => r.dir === comment.dir);
    if (!repo) return asWritten(comment, "unchecked");
    // What was uncommitted then may be committed by now.
    const scopes = comment.uncommitted
      ? [scopeOf(comment), BRANCH]
      : [scopeOf(comment)];
    try {
      for (const scope of scopes) {
        const all = await linesOf(repo, scope, comment.path);
        const range = all && locate(comment, all);
        if (range)
          return {
            comment,
            place: placeOf(comment, range, all),
            state: "found",
          };
      }
      return asWritten(comment, "gone");
    } catch {
      return asWritten(comment, "unchecked");
    }
  };
  return Promise.all(comments.map(find));
}
