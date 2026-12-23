import { useCallback, useState } from "react";
import { type Comment, NO_REVIEW, type Review } from "./review";
import { readText, writeText } from "./storedText";
import { useKept } from "./useKept";

const stored = (taskKey: string) => `jirmux.review:${taskKey}`;
/** Apart from the rest, which may be large: it is written on every keystroke. */
const storedDraft = (taskKey: string) => `jirmux.review-draft:${taskKey}`;

function parse<T>(key: string): Partial<T> | null {
  try {
    return JSON.parse(readText(key) ?? "null");
  } catch {
    return null;
  }
}

const load = (taskKey: string): Review => ({
  ...NO_REVIEW,
  ...parse<Review>(stored(taskKey)),
  draft: parse<Comment>(storedDraft(taskKey)) as Comment | null,
});

/** The task's comments, open editor and viewed files; outlives a restart. */
export function useReview(
  taskKey: string,
): [Review, (change: (r: Review) => Review) => void] {
  const [first] = useState(() => load(taskKey));
  const [review, setReview] = useKept(`review/${taskKey}`, first);
  const update = useCallback(
    (change: (r: Review) => Review) =>
      setReview((old) => {
        const next = change(old);
        const { draft, ...rest } = next;
        // A saved comment is stored before its draft is gone.
        if (next.comments !== old.comments || next.viewed !== old.viewed)
          writeText(stored(taskKey), JSON.stringify(rest));
        if (draft !== old.draft)
          writeText(storedDraft(taskKey), JSON.stringify(draft));
        return next;
      }),
    [setReview, taskKey],
  );
  return [review, update];
}
