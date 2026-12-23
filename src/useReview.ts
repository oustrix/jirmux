import { useCallback, useState } from "react";
import { NO_REVIEW, type Review } from "./review";
import { readText, writeText } from "./storedText";
import { useKept } from "./useKept";

/** Apart, as the editor is written on every keystroke, and as many marks of
 * viewed files must not take the place of comments. */
const PARTS = ["comments", "draft", "viewed"] as const;
const stored = (taskKey: string, part: keyof Review) =>
  `jirmux.review-${part}:${taskKey}`;

function load(taskKey: string): Review {
  const read = <P extends keyof Review>(part: P): Review[P] => {
    try {
      const text = readText(stored(taskKey, part));
      return JSON.parse(text ?? "null") ?? NO_REVIEW[part];
    } catch {
      return NO_REVIEW[part];
    }
  };
  return {
    comments: read("comments"),
    draft: read("draft"),
    viewed: read("viewed"),
  };
}

/**
 * The task's comments, open editor and viewed files; outlives a restart.
 * `unsaved`: what is written is only in memory.
 */
export function useReview(
  taskKey: string,
): [
  review: Review,
  change: (change: (r: Review) => Review) => void,
  unsaved: boolean,
] {
  const [first] = useState(() => load(taskKey));
  const [review, setReview] = useKept(`review/${taskKey}`, first);
  const [failed, setFailed] = useKept<Partial<Record<keyof Review, boolean>>>(
    `review-unsaved/${taskKey}`,
    {},
  );
  const update = useCallback(
    (change: (r: Review) => Review) =>
      setReview((old) => {
        const next = change(old);
        const wrote = PARTS.filter((p) => next[p] !== old[p]).map((p) => [
          p,
          !writeText(stored(taskKey, p), JSON.stringify(next[p])),
        ]);
        if (wrote.length > 0)
          setFailed((was) => ({ ...was, ...Object.fromEntries(wrote) }));
        return next;
      }),
    [setReview, setFailed, taskKey],
  );
  return [review, update, !!(failed.comments || failed.draft)];
}
