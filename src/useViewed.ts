import { useCallback, useEffect, useRef } from "react";
import { type ChangedFile, type Changes, getFileId } from "./api";
import { type Review, viewedKey } from "./review";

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

  const setMark = useCallback(
    (key: string, mark: Review["viewed"][string] | null) =>
      onReview((r) => {
        const { [key]: _, ...viewed } = r.viewed;
        if (mark) viewed[key] = mark;
        return { ...r, viewed };
      }),
    [onReview],
  );

  useEffect(() => {
    // A commit never changes.
    if (!changes || changes.to !== null) return;
    for (const { path, stamp } of changes.files) {
      const key = viewedKey(dir, scope, path);
      const mark = marks[key];
      if (!mark || (mark.stamp === stamp && mark.hash !== null)) continue;
      if (mark.stamp !== stamp && mark.hash === null) {
        // Changed before its content was known.
        setMark(key, null);
        continue;
      }
      const question = `${key} ${mark.stamp} ${stamp}`;
      if (asking.current.has(question)) continue;
      asking.current.add(question);
      getFileId(taskKey, dir, path)
        .then((id) =>
          onReview((r) => {
            const now = r.viewed[key];
            // Unmarked or marked again by the user meanwhile.
            if (now?.stamp !== mark.stamp || now.hash !== mark.hash) return r;
            if (now.hash === null && id.stamp !== now.stamp) return r;
            const { [key]: _, ...viewed } = r.viewed;
            if (now.hash === null || now.hash === id.hash) viewed[key] = id;
            return { ...r, viewed };
          }),
        )
        // Asked again with the next look at the changes.
        .catch(() => {})
        .finally(() => asking.current.delete(question));
    }
  }, [taskKey, dir, scope, changes, marks, onReview, setMark]);

  const has = (f: ChangedFile) =>
    marks[viewedKey(dir, scope, f.path)]?.stamp === f.stamp;
  const toggle = (f: ChangedFile) =>
    setMark(
      viewedKey(dir, scope, f.path),
      has(f) ? null : { stamp: f.stamp, hash: null },
    );
  return { has, toggle };
}
