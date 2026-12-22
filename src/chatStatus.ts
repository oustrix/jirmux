/** Colours of the status line: calm, from half, close to the end. */
export type Level = "ok" | "warn" | "bad";

export function level(percent: number): Level {
  if (percent >= 80) return "bad";
  return percent >= 50 ? "warn" : "ok";
}

/** 85k, 1.0M */
export function tokens(n: number): string {
  // 999 500 and more would round to 1000k.
  if (n >= 999_500) return `${(n / 1_000_000).toFixed(1)}M`;
  return n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);
}

/** Until `at` (Unix seconds): 1d13h, 2h05m, 45m, now. */
export function timeLeft(at: number, now: Date = new Date()): string {
  const min = Math.floor((at - now.getTime() / 1000) / 60);
  if (min < 0) return "now";
  const [d, h, m] = [
    Math.floor(min / 1440),
    Math.floor((min % 1440) / 60),
    min % 60,
  ];
  if (d > 0) return `${d}d${h}h`;
  return h > 0 ? `${h}h${String(m).padStart(2, "0")}m` : `${m}m`;
}
