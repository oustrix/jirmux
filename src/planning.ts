import type { DayOff, PlanIssue, Planning } from "./api";

/** A local calendar day, `YYYY-MM-DD`. */
export type Day = string;

export interface PlanDay {
  day: Day;
  working: boolean;
  /** Label of the user's day off on a weekday; "" when it has none. */
  offLabel: string | null;
  /** Done and scope at the end of the day. */
  done: number;
  scope: number;
  /** Where the plan is at the end of the day; null without an end date. */
  plan: number | null;
}

export type Verdict = {
  kind: "behind" | "on_track" | "ahead";
  by: number;
} | null;

export interface RemainingRow {
  issue: PlanIssue;
  /** The day the issue joined the sprint after its first working day. */
  added: Day | null;
  /** Urgent (High or above) and not started. */
  notStarted: boolean;
  noPoints: boolean;
}

export interface PlanModel {
  unit: "SP" | "tasks";
  today: Day;
  start: Day;
  end: Day | null;
  /** start..end, or start..today without an end date. */
  days: PlanDay[];
  /** N: working days of the sprint. */
  workingTotal: number | null;
  /** E: working days of the sprint before today. */
  workingElapsed: number;
  /** Working days from today (included) to the end. */
  workingLeft: number | null;
  /** Today's number among the working days, counting today if it works;
   * null outside the sprint or without an end date. */
  workingDay: number | null;
  /** The user's days off on weekdays inside the sprint. */
  offDays: number;
  scope: number;
  done: number;
  addedMidSprint: number;
  doneTasks: number;
  totalTasks: number;
  noPointsCount: number;
  planToday: number | null;
  verdict: Verdict;
  pace: number | null;
  neededPace: number | null;
  forecast: Day | "done" | null;
  remaining: RemainingRow[];
  daysOffInSprint: DayOff[];
}

/** Jira Cloud's and Jira Server's default priorities, most urgent first. */
const PRIORITIES = [
  "highest",
  "blocker",
  "critical",
  "high",
  "major",
  "medium",
  "minor",
  "low",
  "trivial",
  "lowest",
];
const URGENT = PRIORITIES.indexOf("high");
const NORMAL = PRIORITIES.indexOf("medium");

/** Position in `PRIORITIES`; unknown and missing ones go last. */
function priorityRank(p: string | null): number {
  const k = PRIORITIES.indexOf((p ?? "").toLowerCase());
  return k < 0 ? PRIORITIES.length : k;
}

/** How urgent a priority is; unknown and missing ones count as low. */
export function priorityLevel(p: string | null): "urgent" | "normal" | "low" {
  const k = priorityRank(p);
  return k <= URGENT ? "urgent" : k <= NORMAL ? "normal" : "low";
}

const pad = (n: number) => String(n).padStart(2, "0");
const dayOf = (d: Date): Day =>
  `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

function parse(ts: string): Date {
  // Jira writes offsets as +0300, which Date does not read.
  return new Date(ts.replace(/([+-]\d{2})(\d{2})$/, "$1:$2"));
}

/** The local day of a Jira timestamp; a bare date is that day. */
export function localDay(ts: string): Day {
  if (/^\d{4}-\d{2}-\d{2}$/.test(ts)) return ts;
  return dayOf(parse(ts));
}

/** Local midnight of a day. */
export function toDate(day: Day): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
}

function addDays(day: Day, n: number): Day {
  const d = toDate(day);
  d.setDate(d.getDate() + n);
  return dayOf(d);
}

/** The sprint's last day: an end before noon (say Monday 10:00) ends it the
 * day before. */
export function sprintEnd(endDate: string): Day {
  const d = parse(endDate);
  return d.getHours() < 12 ? addDays(dayOf(d), -1) : dayOf(d);
}

function isWeekend(day: Day): boolean {
  const wd = toDate(day).getDay();
  return wd === 0 || wd === 6;
}

const dayOff = (daysOff: DayOff[], day: Day) =>
  daysOff.find((o) => o.from <= day && day <= o.to);

const isWorking = (daysOff: DayOff[], day: Day) =>
  !isWeekend(day) && !dayOff(daysOff, day);

function range(from: Day, to: Day): Day[] {
  const out: Day[] = [];
  for (let d = from; d <= to; d = addDays(d, 1)) out.push(d);
  return out;
}

/** The day the issue last joined the sprint, or its creation day. */
function joinedDay(i: PlanIssue, sprintId: number): Day {
  let joined = localDay(i.created);
  let inside = false;
  for (const c of i.sprint_changes) {
    const now = c.sprint_ids.includes(sprintId);
    if (now && !inside) joined = localDay(c.at);
    inside = now;
  }
  return joined;
}

/** Whether the issue is done at the end of a day, by its status history.
 * A status no current issue holds has no known category: it keeps the
 * previous state. The last change ends in the current status, which also
 * covers a changelog cut short before the latest transitions. */
function doneAt(
  i: PlanIssue,
  category: Map<string, string>,
): (day: Day) => boolean {
  const doneNow = i.status_category === "done";
  if (i.status_changes.length === 0) {
    const created = localDay(i.created);
    return (day) => doneNow && created <= day;
  }
  let state = false;
  const changes = i.status_changes.map((c, n, all) => {
    const cat = category.get(c.to);
    if (n === all.length - 1) state = doneNow;
    else if (cat !== undefined) state = cat === "done";
    return { day: localDay(c.at), done: state };
  });
  return (day) => {
    let done = false;
    for (const c of changes) {
      if (c.day > day) break;
      done = c.done;
    }
    return done;
  };
}

const FORECAST_MAX_DAYS = 5 * 366;

export const round1 = (n: number) => Math.round(n * 10) / 10;

export function buildPlan(p: Planning, today: Date): PlanModel | null {
  const sprint = p.sprint;
  if (!sprint?.start_date) return null;
  const start = localDay(sprint.start_date);
  const end = sprint.end_date ? sprintEnd(sprint.end_date) : null;
  const now = dayOf(today);
  const off = p.days_off;
  const working = (d: Day) => isWorking(off, d);

  const unit = p.issues.some((i) => i.story_points !== null) ? "SP" : "tasks";
  const points = (i: PlanIssue) =>
    unit === "tasks" ? 1 : (i.story_points ?? 0);

  const sprintDays = end ? range(start, end) : [];
  const firstWorking = sprintDays.find(working) ?? start;
  const category = new Map(p.issues.map((i) => [i.status, i.status_category]));
  const tracked = p.issues.map((i) => {
    const joined = joinedDay(i, sprint.id);
    const from = joined <= firstWorking ? start : joined;
    return {
      issue: i,
      from,
      added: from === start ? null : from,
      doneAt: doneAt(i, category),
    };
  });

  const workingTotal = end ? sprintDays.filter(working).length : null;
  const workingThrough = (d: Day) =>
    sprintDays.filter((x) => x <= d && working(x)).length;
  // Working days before today: inside the sprint for the plan, and all of
  // them for the pace, which goes on counting while a sprint overruns.
  const workedDays = range(start, addDays(now, -1)).filter(working).length;
  const workingElapsed = end ? workingThrough(addDays(now, -1)) : workedDays;
  const workingLeft = end
    ? sprintDays.filter((x) => x >= now && working(x)).length
    : null;

  const scope = tracked.reduce((s, t) => s + points(t.issue), 0);
  const isDone = (i: PlanIssue) => i.status_category === "done";
  const done = tracked.reduce(
    (s, t) => s + (isDone(t.issue) ? points(t.issue) : 0),
    0,
  );

  const plan = (d: Day) =>
    workingTotal ? (scope * workingThrough(d)) / workingTotal : null;
  const days = (end ? sprintDays : range(start, now)).map((day) => {
    const o = isWeekend(day) ? undefined : dayOff(off, day);
    const inScope = tracked.filter((t) => t.from <= day);
    return {
      day,
      working: working(day),
      offLabel: o ? o.label : null,
      done: inScope.reduce(
        (s, t) => s + (t.doneAt(day) ? points(t.issue) : 0),
        0,
      ),
      scope: inScope.reduce((s, t) => s + points(t.issue), 0),
      plan: plan(day),
    };
  });

  // The plan at the end of yesterday: E working days done.
  const planToday = plan(addDays(now, -1));
  let verdict: Verdict = null;
  if (planToday !== null) {
    const diff = done - planToday;
    verdict =
      Math.abs(diff) < 1
        ? { kind: "on_track", by: 0 }
        : { kind: diff < 0 ? "behind" : "ahead", by: round1(Math.abs(diff)) };
  }

  const left = scope - done;
  const pace = workedDays > 0 ? done / workedDays : null;
  const neededPace = workingLeft && left > 0 ? left / workingLeft : null;
  let forecast: Day | "done" | null = null;
  // Estimated work can be over while unestimated tasks are still open.
  if (left <= 0)
    forecast = tracked.every((t) => isDone(t.issue)) ? "done" : null;
  else if (end && pace) {
    // Bounded: days off can cover years, and then there is no forecast.
    // left / pace in integers: the float quotient can land just above an
    // exact number of days and round up a day too many.
    let need = Math.ceil((left * workedDays) / done - 1e-9);
    let d = now;
    for (let n = 0; n < FORECAST_MAX_DAYS; n++, d = addDays(d, 1)) {
      if (working(d) && --need === 0) {
        forecast = d;
        break;
      }
    }
  }

  const remaining = tracked
    .filter((t) => !isDone(t.issue))
    // A stable sort: Rank order within a priority.
    .sort(
      (a, b) => priorityRank(a.issue.priority) - priorityRank(b.issue.priority),
    )
    .map((t) => ({
      issue: t.issue,
      added: t.added,
      notStarted:
        priorityLevel(t.issue.priority) === "urgent" &&
        t.issue.status_category === "new",
      noPoints: unit === "SP" && t.issue.story_points === null,
    }));

  const last = end ?? now;
  return {
    unit,
    today: now,
    start,
    end,
    days,
    workingTotal,
    workingElapsed,
    workingLeft,
    workingDay: end && start <= now && now <= end ? workingThrough(now) : null,
    offDays: days.filter((d) => d.offLabel !== null).length,
    scope,
    done,
    addedMidSprint: tracked.reduce(
      (s, t) => s + (t.added ? points(t.issue) : 0),
      0,
    ),
    doneTasks: tracked.filter((t) => isDone(t.issue)).length,
    totalTasks: tracked.length,
    noPointsCount:
      unit === "SP"
        ? p.issues.filter((i) => i.story_points === null).length
        : 0,
    planToday,
    verdict,
    pace,
    neededPace,
    forecast,
    remaining,
    daysOffInSprint: off.filter((o) => o.from <= last && o.to >= start),
  };
}
