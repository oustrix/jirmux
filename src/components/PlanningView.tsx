import { useEffect, useMemo, useState } from "react";
import { type DayOff, getPlanning, type Planning } from "../api";
import {
  buildPlan,
  type PlanModel,
  priorityLevel,
  type RemainingRow,
} from "../planning";
import { fmtDay, fmtNum, fmtRange, unitFor } from "../planningFormat";
import { usePoll } from "../usePoll";
import type { useUpdater } from "../useUpdater";
import BurnupChart from "./BurnupChart";
import DaysOffPanel from "./DaysOffPanel";
import TopBar, { type View } from "./TopBar";

interface Props {
  /** Whether the tab is the one on screen: only then it polls. */
  active: boolean;
  /** The last answer, kept by the parent across remounts (settings unmount
   * the tab): shown at once while a fresh one loads. */
  cache: { current: Planning | null };
  /** A Jira settings check that failed after Settings closed. */
  settingsError: string | null;
  updater: ReturnType<typeof useUpdater>;
  onSelect: (key: string) => void;
  onView: (v: View) => void;
}

/** The changelog makes the answer heavy: poll it rarely, and only while the
 * tab is open. */
const PLANNING_POLL_MS = 120_000;

const plural = (n: number, one: string, many = `${one}s`) =>
  `${n} ${n === 1 ? one : many}`;

export default function PlanningView(p: Props) {
  const { data, error, lastOk } = usePoll(getPlanning, PLANNING_POLL_MS, {
    active: p.active,
  });
  // Days off saved here: the commands answer with the new list, so the plan
  // is redrawn without asking Jira again.
  const [daysOff, setDaysOff] = useState<DayOff[] | null>(null);
  const base = data ?? p.cache.current;
  const planning = useMemo(
    () => (base && daysOff ? { ...base, days_off: daysOff } : base),
    [base, daysOff],
  );
  useEffect(() => {
    if (planning) p.cache.current = planning;
  }, [planning, p.cache]);
  // "today" is the time of the answer, of the edit, or of coming on screen:
  // the tab may have been away overnight.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `active` renews the date
  const model = useMemo(
    () => (planning ? buildPlan(planning, new Date()) : null),
    [planning, p.active],
  );

  let body: React.ReactNode;
  if (!planning) {
    body = (
      <div className="placeholder">
        {error ? <span className="err-text">{error.message}</span> : "Loading…"}
      </div>
    );
  } else if (!model) {
    body = <div className="placeholder">No active sprint</div>;
  } else {
    body = (
      <div className="plan">
        <div className="sprint-line">{sprintLine(model)}</div>
        <Stats m={model} />
        <BurnupChart model={model} />
        <div className="plan-row">
          <Remaining m={model} onSelect={p.onSelect} />
          <DaysOffPanel
            daysOff={model.daysOffInSprint}
            onChanged={setDaysOff}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="board-root">
      <TopBar
        title={
          planning ? (planning.sprint?.name ?? "No active sprint") : "Planning"
        }
        view="planning"
        onView={p.onView}
        error={p.settingsError ?? (planning ? (error?.message ?? null) : null)}
        lastOk={lastOk}
        updater={p.updater}
      />
      <div className="plan-scroll">{body}</div>
    </div>
  );
}

function sprintLine(m: PlanModel): string {
  if (!m.end) return `${fmtDay(m.start)} – no end date`;
  const parts = [fmtRange(m.start, m.end)];
  if (m.today > m.end) parts.push("sprint ended");
  else if (m.workingDay)
    parts.push(`working day ${m.workingDay} of ${m.workingTotal}`);
  if (m.offDays > 0) parts.push(plural(m.offDays, "day off", "days off"));
  if (m.today <= m.end)
    parts.push(`${plural(m.workingLeft ?? 0, "working day")} left`);
  return parts.join(" · ");
}

function Stats({ m }: { m: PlanModel }) {
  const u = m.unit;
  const v = m.verdict;
  const verdict =
    v === null
      ? "—"
      : v.kind === "on_track"
        ? "On track"
        : `${v.kind === "behind" ? "Behind" : "Ahead"} by ${fmtNum(v.by)} ${unitFor(v.by, u)}`;
  const added =
    m.addedMidSprint > 0
      ? ` · +${fmtNum(m.addedMidSprint)} ${unitFor(m.addedMidSprint, u)} added mid-sprint`
      : "";
  const forecast =
    m.forecast === "done"
      ? "Done"
      : m.forecast
        ? `~${fmtDay(m.forecast)}`
        : "—";
  return (
    <div className="stats">
      <div className={`stat verdict ${v?.kind ?? ""}`}>
        <div className="lbl">Status</div>
        <div className="val">{verdict}</div>
        <div className="sub">
          {m.planToday === null
            ? m.end
              ? "No working days in this sprint"
              : "Sprint has no end date"
            : `plan for today ${fmtNum(m.planToday)} ${unitFor(m.planToday, u)}, done ${fmtNum(m.done)} ${unitFor(m.done, u)}`}
        </div>
      </div>
      <div className="stat">
        <div className="lbl">Done</div>
        <div className="val">
          {fmtNum(m.done)} / {fmtNum(m.scope)} {unitFor(m.scope, u)}
        </div>
        <div className="sub">
          {m.doneTasks} of {plural(m.totalTasks, "task")}
          {added}
        </div>
      </div>
      <div className="stat">
        <div className="lbl">Needed pace</div>
        <div className="val">
          {m.neededPace === null ? "—" : `${fmtNum(m.neededPace)} ${u}/day`}
        </div>
        <div className="sub">
          {m.pace === null
            ? "no finished working days yet"
            : `your pace so far ${fmtNum(m.pace)} ${u}/day`}
        </div>
      </div>
      <div className="stat">
        <div className="lbl">Forecast</div>
        <div className="val">{forecast}</div>
        <div className="sub">
          {m.end
            ? `at current pace · sprint ends ${fmtDay(m.end)}`
            : "needs the sprint's end date"}
        </div>
      </div>
    </div>
  );
}

const PRIO_CLASS = {
  urgent: "prio-high",
  normal: "prio-med",
  low: "prio-low",
} as const;

function Remaining({
  m,
  onSelect,
}: {
  m: PlanModel;
  onSelect: (key: string) => void;
}) {
  const u = m.unit;
  const left = m.scope - m.done;
  const fits =
    m.pace !== null && m.workingLeft
      ? ` · at your pace ~${fmtNum(m.pace * m.workingLeft)} ${unitFor(m.pace * m.workingLeft, u)} in ${plural(m.workingLeft, "working day")}`
      : "";
  const noSp =
    m.noPointsCount > 0
      ? ` · ${plural(m.noPointsCount, "task")} without story points ${m.noPointsCount === 1 ? "isn't" : "aren't"} counted`
      : "";
  return (
    <div className="plan-panel">
      <h3>Remaining · by priority</h3>
      {m.remaining.length === 0 ? (
        <div className="muted">Everything is done.</div>
      ) : (
        <table className="remaining">
          <thead>
            <tr>
              <th>Task</th>
              <th>Priority</th>
              <th>Status</th>
              <th className="num">{u}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {m.remaining.map((r) => (
              <Row key={r.issue.key} r={r} unit={u} onSelect={onSelect} />
            ))}
          </tbody>
        </table>
      )}
      <div className="foot">
        {fmtNum(left)} {unitFor(left, u)} left{fits}
        {noSp}
      </div>
    </div>
  );
}

function Row({
  r,
  unit,
  onSelect,
}: {
  r: RemainingRow;
  unit: "SP" | "tasks";
  onSelect: (key: string) => void;
}) {
  const i = r.issue;
  return (
    <tr className="clickable" onClick={() => onSelect(i.key)}>
      <td>
        <span className="key">{i.key}</span> {i.summary}
        {r.added && <span className="added"> added {fmtDay(r.added)}</span>}
      </td>
      <td className={PRIO_CLASS[priorityLevel(i.priority)]}>
        {i.priority ?? "—"}
      </td>
      <td>
        <span className="status-pill">{i.status}</span>
      </td>
      <td className={`num${r.noPoints ? " warn" : ""}`}>
        {unit === "tasks" ? "" : r.noPoints ? "—" : fmtNum(i.story_points ?? 0)}
      </td>
      <td className="risk">
        {r.notStarted ? "⚠ not started" : r.noPoints ? "no SP" : ""}
      </td>
    </tr>
  );
}
