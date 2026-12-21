const KEY = "jirmux.collapsedStatuses";

/** Statuses whose board columns are collapsed. */
export function getCollapsed(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function saveCollapsed(statuses: string[]): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(statuses));
  } catch {
    // storage unavailable: the choice lasts until restart
  }
}
