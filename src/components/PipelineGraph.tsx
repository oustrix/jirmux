import { useId } from "react";
import type { Now, PipeStep, Run, Scheme } from "../api";
import {
  besidePath,
  bounds,
  edgePath,
  NODE,
  origin,
  type Pos,
  solutionStep,
  stepLine,
} from "../pipeline";
import "./Pipeline.css";

interface Props {
  scheme: Scheme;
  /** Without one the steps have no states. */
  at?: { run: Run; now: Now };
  selected?: string | null;
  /** Without it the steps are not to be clicked. */
  onSelect?: (id: string) => void;
}

const whoDoes = (step: PipeStep) =>
  step.kind === "agent"
    ? step.agent
    : step.kind === "approval"
      ? "you"
      : step.kind === "command"
        ? "command"
        : "built in";

/** The steps of a pipeline and the order they go in. */
export default function PipelineGraph({
  scheme,
  at: states,
  selected,
  onSelect,
}: Props) {
  const arrow = useId();
  const { steps } = scheme;
  const [left, top] = origin(steps);
  const at = (s: PipeStep): Pos => [s.pos[0] - left, s.pos[1] - top];
  const offers = states?.run.offered ? solutionStep(states.run)?.id : undefined;
  const { run, now } = states ?? {};
  const time = Date.now() / 1000;
  return (
    <div className="pl-scroll">
      <div className="pl-stage" style={bounds(steps)}>
        <svg aria-hidden="true">
          <defs>
            <marker
              id={arrow}
              viewBox="0 0 8 8"
              refX="7"
              refY="4"
              markerWidth="7"
              markerHeight="7"
              orient="auto"
            >
              <path d="M0 0L8 4L0 8z" />
            </marker>
          </defs>
          {steps.flatMap((to) =>
            steps
              .filter((from) => to.after.includes(from.id))
              .map((from) => (
                <path
                  className="pl-edge"
                  key={`${from.id} ${to.id}`}
                  d={edgePath(at(from), at(to))}
                  markerEnd={`url(#${arrow})`}
                />
              )),
          )}
          {steps.flatMap((to) =>
            steps
              .filter(
                (from) => to.kind === "agent" && to.receives?.includes(from.id),
              )
              .map((from) => (
                <path
                  className="pl-edge pl-beside"
                  key={`${from.id} ${to.id}`}
                  d={besidePath(at(from), at(to))}
                  markerEnd={`url(#${arrow})`}
                />
              )),
          )}
        </svg>
        {steps.map((step) => {
          const s = run?.steps[step.id];
          const offered = step.id === offers;
          const [x, y] = at(step);
          const look = {
            className: `pl-node ${offered ? "needs_you" : (s?.state ?? "")}`,
            title: step.name,
            style: { left: x, top: y, ...NODE },
          };
          const body = (
            <>
              <b>{step.name}</b>
              <small>
                {offered
                  ? "● new solution"
                  : s && now
                    ? stepLine(s, now.steps[step.id], time)
                    : whoDoes(step)}
              </small>
            </>
          );
          if (!onSelect) {
            return (
              <div key={step.id} {...look}>
                {body}
              </div>
            );
          }
          return (
            <button
              type="button"
              key={step.id}
              {...look}
              aria-pressed={step.id === selected}
              onClick={() => onSelect(step.id)}
            >
              {body}
            </button>
          );
        })}
      </div>
    </div>
  );
}
