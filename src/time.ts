const LOCALE = "en-GB";

const hhmmss = (d: Date) => d.toLocaleTimeString(LOCALE, { hour12: false });

/** "18:05" */
export const hhmm = (d: Date) =>
  d.toLocaleTimeString(LOCALE, { hour: "2-digit", minute: "2-digit" });

/** Time of day, prefixed with the date when it is not today. */
export function updatedAt(d: Date, now: Date = new Date()): string {
  if (d.toDateString() === now.toDateString()) return hhmmss(d);
  const date = d.toLocaleDateString(LOCALE, {
    day: "numeric",
    month: "short",
    ...(d.getFullYear() !== now.getFullYear() && { year: "numeric" }),
  });
  return `${date} ${hhmmss(d)}`;
}

export function relativeTime(
  iso: string | null,
  now: Date = new Date(),
): string {
  if (!iso) return "";
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return "";
  const sec = Math.max(0, Math.floor((now.getTime() - t) / 1000));
  if (sec < 60) return "just now";
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min} min ago`;
  const h = Math.floor(min / 60);
  if (h < 24) return `${h} h ago`;
  const d = Math.floor(h / 24);
  if (d === 1) return "yesterday";
  if (d < 30) return `${d} days ago`;
  return new Date(t).toLocaleDateString(LOCALE);
}

const DATE_ONLY = /^(\d{4})-(\d{2})-(\d{2})$/;

/** "17 Dec 2026"; a bare `YYYY-MM-DD` is a local date, not UTC midnight. */
export function shortDate(value: string | null): string {
  if (!value) return "";
  const m = DATE_ONLY.exec(value);
  const d = m
    ? new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]))
    : new Date(value);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleDateString(LOCALE, {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
}
