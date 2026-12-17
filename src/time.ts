const LOCALE = "en-GB";

const hhmmss = (d: Date) => d.toLocaleTimeString(LOCALE, { hour12: false });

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
