import { useEffect, useMemo, useRef } from "react";
import { type ChangedFile, type Changes, getFileId } from "./api";
import { type Review, viewedKey, withMark } from "./review";

interface Options {
  taskKey: string;
  dir: string;
  /** Each view of the changes has marks of its own. */
  scope: string;
  changes: Changes | null;
  marks: Review["viewed"];
  onReview: (change: (r: Review) => Review) => void;
}

/**
 * Which files were looked through. A mark belongs to the content of a file:
 * its `stamp` tells cheaply that nothing changed, the hash that it is the same
 * after all, as when it was only committed.
 */
export function useViewed(o: Options) {
  const { taskKey, dir, scope, changes, marks, onReview } = o;
  const asking = useRef(new Set<string>());

  useEffect(() => {
    // A commit never changes.
    if (!changes || changes.to !== null) return;
    const lost: string[] = [];
    const questions = changes.files.flatMap(({ path, stamp }) => {
      const key = viewedKey(dir, scope, path);
      const mark = marks[key];
      if (!mark || (mark.stamp === stamp && mark.hash !== null)) return [];
      if (mark.stamp !== stamp && mark.hash === null) {
        // Changed before its content was known.
        lost.push(key);
        return [];
      }
      const name = `${key} ${mark.stamp} ${stamp}`;
      return asking.current.has(name) ? [] : [{ name, key, mark, path }];
    });
    if (lost.length > 0)
      onReview((r) => lost.reduce((all, key) => withMark(all, key, null), r));
    if (questions.length === 0) return;
    for (const q of questions) asking.current.add(q.name);
    // One change for all answers: a rebase touches many files at once.
    void Promise.all(
      questions.map((q) =>
        // Asked again with the next look at the changes.
        getFileId(taskKey, dir, q.path).catch(() => null),
      ),
    ).then((ids) => {
      for (const q of questions) asking.current.delete(q.name);
      onReview((r) =>
        questions.reduce((all, { key, mark }, i) => {
          const id = ids[i];
          const now = all.viewed[key];
          // Unmarked or marked again by the user meanwhile.
          if (!id || now?.stamp !== mark.stamp || now.hash !== mark.hash)
            return all;
          if (now.hash === null)
            return id.stamp === now.stamp ? withMark(all, key, id) : all;
          // The list is older than the answer: nothing to change yet.
          if (now.hash === id.hash && now.stamp === id.stamp) return all;
          return withMark(all, key, now.hash === id.hash ? id : null);
        }, r),
      );
    });
  }, [taskKey, dir, scope, changes, marks, onReview]);

  const viewed = useMemo(
    () =>
      new Set(
        changes?.files
          .filter(
            (f) => marks[viewedKey(dir, scope, f.path)]?.stamp === f.stamp,
          )
          .map((f) => f.path),
      ),
    [changes, marks, dir, scope],
  );
  const toggle = ({ path, stamp }: ChangedFile) =>
    onReview((r) =>
      withMark(
        r,
        viewedKey(dir, scope, path),
        viewed.has(path) ? null : { stamp, hash: null },
      ),
    );
  return { viewed, toggle };
}
