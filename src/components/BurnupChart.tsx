import { type Day, type PlanModel, toDate } from "../planning";
import { fmtDay, fmtNum, unitFor } from "../planningFormat";

const W = 1000;
const H = 230;
const LEFT = 36;
const RIGHT = 12;
const TOP = 20;
const BOTTOM = 200;
/** Room the gap label needs to its right, in viewBox units. */
const GAP_LABEL_ROOM = 80;

/** Done, plan and scope per day; weekends and days off shaded. */
export default function BurnupChart({ model }: { model: PlanModel }) {
  const { days, today } = model;
  if (days.length === 0) {
    return (
      <div className="plan-panel">
        <h3>Burn-up</h3>
        <div className="muted">The sprint has not started yet.</div>
      </div>
    );
  }
  const cell = (W - LEFT - RIGHT) / days.length;
  const max = Math.max(1, model.scope, ...days.map((d) => d.scope));
  const x = (i: number) => LEFT + i * cell;
  const y = (v: number) => BOTTOM - (v / max) * (BOTTOM - TOP);
  // A value at the end of day i sits on the right edge of its column.
  const line = (vals: (number | null)[]) =>
    [`${x(0)},${y(0)}`]
      .concat(
        vals.flatMap((v, i) => (v === null ? [] : [`${x(i + 1)},${y(v)}`])),
      )
      .join(" ");
  const todayIdx = days.findIndex((d) => d.day === today);
  const doneVals = days.map((d) => (d.day <= today ? d.done : null));
  const scopePts = days
    .flatMap((d, i) => [`${x(i)},${y(d.scope)}`, `${x(i + 1)},${y(d.scope)}`])
    .join(" ");
  const hasPlan = days.some((d) => d.plan !== null);
  // Where the plan and done part at today, as the Status card counts it.
  const v = model.verdict;
  const gap =
    todayIdx >= 0 && v && v.kind !== "on_track" && model.planToday !== null
      ? {
          x: x(todayIdx + 0.5) + 6,
          plan: model.planToday,
          kind: v.kind,
          label: `${v.kind === "behind" ? "−" : "+"}${fmtNum(v.by)} ${unitFor(v.by, model.unit)}`,
        }
      : null;
  const label = (d: Day, i: number) =>
    i === 0 || d.endsWith("-01") || toDate(d).getDay() === 1
      ? fmtDay(d)
      : d.slice(8).replace(/^0/, "");

  return (
    <div className="plan-panel">
      <h3>Burn-up</h3>
      <div className="legend">
        <span className="l-done">Done</span>
        {hasPlan && <span className="l-plan">Plan</span>}
        <span className="l-scope">Scope</span>
        <span className="l-off">Weekend / day off</span>
      </div>
      <svg
        className="burnup"
        viewBox={`0 0 ${W} ${H}`}
        role="img"
        aria-label="Burn-up chart"
      >
        {days.map((d, i) =>
          d.working ? null : (
            <rect
              key={d.day}
              className="off-day"
              x={x(i)}
              y={TOP}
              width={cell}
              height={BOTTOM - TOP}
            >
              {d.offLabel !== null && <title>{d.offLabel || "Day off"}</title>}
            </rect>
          ),
        )}
        <line
          className="axis"
          x1={LEFT}
          y1={BOTTOM}
          x2={W - RIGHT}
          y2={BOTTOM}
        />
        <line
          className="grid"
          x1={LEFT}
          y1={y(max / 2)}
          x2={W - RIGHT}
          y2={y(max / 2)}
        />
        <text x={4} y={BOTTOM + 4}>
          0
        </text>
        <text x={4} y={y(max / 2) + 4}>
          {fmtNum(max / 2)}
        </text>
        <text x={4} y={TOP + 4}>
          {fmtNum(max)}
        </text>
        {todayIdx >= 0 && (
          <>
            <line
              className="today"
              x1={x(todayIdx + 0.5)}
              y1={TOP - 6}
              x2={x(todayIdx + 0.5)}
              y2={BOTTOM}
            />
            <text className="today-label" x={x(todayIdx + 0.5) + 4} y={TOP - 8}>
              today
            </text>
          </>
        )}
        <polyline className="scope" points={scopePts} />
        {hasPlan && (
          <polyline className="plan" points={line(days.map((d) => d.plan))} />
        )}
        <polyline className="done" points={line(doneVals)} />
        {gap && (
          <>
            <line
              className={`gap ${gap.kind}`}
              x1={gap.x}
              y1={y(gap.plan)}
              x2={gap.x}
              y2={y(model.done)}
            />
            {/* Near the right edge the label goes left of the marker. */}
            <text
              className={`gap-label ${gap.kind}`}
              x={gap.x > W - RIGHT - GAP_LABEL_ROOM ? gap.x - 6 : gap.x + 6}
              textAnchor={gap.x > W - RIGHT - GAP_LABEL_ROOM ? "end" : "start"}
              y={(y(gap.plan) + y(model.done)) / 2 + 4}
            >
              {gap.label}
            </text>
          </>
        )}
        {days.map((d, i) => (
          <text key={d.day} x={x(i) + cell / 2} y={H - 6} textAnchor="middle">
            {label(d.day, i)}
          </text>
        ))}
      </svg>
    </div>
  );
}
