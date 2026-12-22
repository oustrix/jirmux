import { useCallback, useState } from "react";
import { NO_REVIEW, type Review } from "./review";
import { readText, writeText } from "./storedText";
import { useKept } from "./useKept";

const stored = (taskKey: string) => `jirmux.review:${taskKey}`;

function load(taskKey: string): Review {
  try {
    const saved = JSON.parse(readText(stored(taskKey)) ?? "{}");
    return {
      comments: Array.isArray(saved.comments) ? saved.comments : [],
      draft: saved.draft ?? null,
      viewed: saved.viewed ?? {},
    };
  } catch {
    return NO_REVIEW;
  }
}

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
        if (next !== old) writeText(stored(taskKey), JSON.stringify(next));
        return next;
      }),
    [setReview, taskKey],
  );
  return [review, update];
}
