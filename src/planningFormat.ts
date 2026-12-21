import type { Day } from "./planning";

/** "Dec 30" for a local `YYYY-MM-DD` day. */
export function fmtDay(day: Day): string {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
  });
}

/** One decimal at most: 11, 2.2, 4.3. */
export const fmtNum = (n: number) => String(Math.round(n * 10) / 10);

export const fmtRange = (from: Day, to: Day) =>
  from === to ? fmtDay(from) : `${fmtDay(from)} – ${fmtDay(to)}`;
