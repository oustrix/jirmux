import { type Day, round1, toDate } from "./planning";

/** "Dec 30" for a local `YYYY-MM-DD` day. */
export function fmtDay(day: Day): string {
  return toDate(day).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
  });
}

/** One decimal at most: 11, 2.2, 4.3. */
export const fmtNum = (n: number) => String(round1(n));

export const fmtRange = (from: Day, to: Day) =>
  from === to ? fmtDay(from) : `${fmtDay(from)} – ${fmtDay(to)}`;

/** "SP" stays as is; tasks agree with the number: 1 task, 1.3 tasks. */
export const unitFor = (n: number, unit: "SP" | "tasks") =>
  unit === "SP" ? "SP" : n === 1 ? "task" : "tasks";
