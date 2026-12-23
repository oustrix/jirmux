import { getChanges, getFileDiff, type Scope, type TaskRepo } from "./api";
import { readBase } from "./diffPlace";
import { diffLines, type Line } from "./diffRows";
import { type Comment, inScope, locate, type Note, placeOf } from "./review";

/** The changes the comment was made on. */
export const scopeOf = (c: Comment): Scope =>
  c.commit ? { kind: "commit", sha: c.commit } : { kind: "branch" };

/** Where the comments of one repository and scope are now. */
async function findNotes(
  taskKey: string,
  repo: TaskRepo,
  comments: Comment[],
): Promise<Note[]> {
  const changes = await getChanges(
    taskKey,
    repo.dir,
    scopeOf(comments[0]),
    readBase(repo.path),
  );
  const diffs = new Map<string, Promise<Line[]>>();
  return Promise.all(
    comments.map(async (comment) => {
      const file = changes.files.find((f) => f.path === comment.path);
      if (!file) return { ...asWritten(comment), gone: !changes.cut };
      const lines =
        diffs.get(file.path) ??
        getFileDiff(taskKey, repo.dir, changes, file).then((d) =>
          diffLines(d.diff),
        );
      diffs.set(file.path, lines);
      const all = await lines;
      const range = locate(comment, all);
      return { comment, place: placeOf(comment, range, all), gone: !range };
    }),
  );
}

const asWritten = (comment: Comment): Note => ({
  comment,
  place: placeOf(comment, null, []),
  gone: false,
});

/** The comments and where they are now: the agent may have moved the lines of files that are not open. */
export async function currentNotes(
  taskKey: string,
  repos: TaskRepo[],
  comments: Comment[],
): Promise<Note[]> {
  const groups: Comment[][] = [];
  for (const c of comments) {
    const group = groups.find(([o]) => inScope(o, c.dir, c.commit));
    if (group) group.push(c);
    else groups.push([c]);
  }
  const found = await Promise.all(
    groups.map(async (group) => {
      const repo = repos.find((r) => r.dir === group[0].dir);
      try {
        if (repo) return await findNotes(taskKey, repo, group);
      } catch {
        // The code is quoted: the numbers it was written with will do.
      }
      return group.map(asWritten);
    }),
  );
  return found.flat();
}
