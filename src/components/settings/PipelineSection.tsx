import { useEffect, useRef, useState } from "react";
import {
  type PipelineSettings,
  pipelineScheme,
  revmuxFound,
  setPipelineSettings,
} from "../../api";
import { useSerialSave } from "../../useSerialSave";
import PipelineGraph from "../PipelineGraph";
import { useAgentFiles } from "./agentWrites";
import "./PipelineSection.css";
import { Group, type PaneProps, Row, SaveMark, Toggle } from "./ui";

type Limit = "tasks" | "architects" | "reviews" | "review_tokens";
const LIMITS: [Limit, string][] = [
  ["tasks", "Tasks after approval"],
  ["architects", "Architects"],
  ["reviews", "Reviews"],
];
/** In millions. */
const TOKENS: Limit = "review_tokens";
/** Null for anything but a whole number the backend takes. */
const parse = (limit: Limit, text: string) =>
  (limit === TOKENS ? /^[1-9]\d{0,2}$/ : /^[1-9]$/).test(text.trim())
    ? Number(text)
    : null;

export default function PipelineSection({
  settings,
  onChanged,
  highlight,
  active,
}: PaneProps) {
  const [auto, setAuto] = useState(settings.pipeline.auto);
  const [text, setText] = useState({
    tasks: String(settings.pipeline.tasks),
    architects: String(settings.pipeline.architects),
    reviews: String(settings.pipeline.reviews),
    review_tokens: String(settings.pipeline.review_tokens),
  });
  // What the config holds, and what it will hold after the saves on their way.
  const saved = useRef(settings.pipeline);
  const target = useRef(settings.pipeline);

  const { submit, status, error } = useSerialSave<PipelineSettings>(
    async (v, { isLatest }) => {
      try {
        await setPipelineSettings(v);
      } catch (e) {
        if (isLatest()) {
          target.current = saved.current;
          setAuto(saved.current.auto);
        }
        throw e;
      }
      saved.current = v;
      onChanged({ pipeline: v });
    },
  );

  const commit = (patch: Partial<PipelineSettings>) => {
    const was = target.current;
    const next = { ...was, ...patch };
    const keys = Object.keys(patch) as (keyof PipelineSettings)[];
    if (keys.every((key) => next[key] === was[key])) return;
    target.current = next;
    submit(next);
  };
  const typed = (limit: Limit) =>
    parse(limit, text[limit]) ?? target.current[limit];
  const commitLimits = () =>
    commit({
      tasks: typed("tasks"),
      architects: typed("architects"),
      reviews: typed("reviews"),
      review_tokens: typed("review_tokens"),
    });

  // Leaving takes the field away without a blur.
  const leave = useRef(commitLimits);
  leave.current = commitLimits;
  useEffect(() => {
    if (active) return () => leave.current();
  }, [active]);

  const isBad = (limit: Limit) => parse(limit, text[limit]) === null;
  const field = (limit: Limit, label: string) => (
    <label key={limit} className="ps-limit">
      {label}
      <input
        inputMode="numeric"
        aria-invalid={isBad(limit)}
        value={text[limit]}
        onChange={(e) => setText((t) => ({ ...t, [limit]: e.target.value }))}
        onBlur={commitLimits}
        onKeyDown={(e) => e.key === "Enter" && commitLimits()}
      />
    </label>
  );
  return (
    <>
      <Group>
        <Row
          id="pipeline.auto"
          label="Prepare solutions by itself"
          hint="After a successful analysis; for an analytics task its research. Code is written only after To factory"
          highlight={highlight}
        >
          <SaveMark status={status} message={error?.message} />
          <Toggle
            label="Prepare solutions by itself"
            checked={auto}
            onChange={(v) => {
              setAuto(v);
              commit({ auto: v });
            }}
          />
        </Row>
        <Row
          id="pipeline.limits"
          label="At the same time"
          highlight={highlight}
        >
          {LIMITS.some(([limit]) => isBad(limit)) && (
            <span className="err-text">Whole numbers from 1 to 9</span>
          )}
          {LIMITS.map(([limit, label]) => field(limit, label))}
        </Row>
        <Row
          id="pipeline.review"
          label="Review of the code"
          hint={<Revmux active={active} />}
          highlight={highlight}
        >
          {isBad(TOKENS) && (
            <span className="err-text">Whole millions from 1 to 999</span>
          )}
          {field(TOKENS, "Tokens for the reviews of a task, in millions")}
        </Row>
      </Group>
      <SchemeView active={active} />
      <AnalyticsView active={active} />
    </>
  );
}

/** The program that reviews the code. */
function Revmux({ active }: { active: boolean }) {
  const { data } = useAgentFiles(revmuxFound, active);
  if (data === null) return null;
  return data
    ? "revmux: found"
    : "revmux: not found. Install it to have the code reviewed";
}

const forCode = () => pipelineScheme("dev");
const forAnalytics = () => pipelineScheme("analytics");

/** The steps of a task that ends in no code. */
function AnalyticsView({ active }: { active: boolean }) {
  const { data, error } = useAgentFiles(forAnalytics, active);
  const wrong = error ?? data?.error;
  return (
    <Group footer="For the type Process task, and for [Аналитика] or [Analytics] in the summary">
      <div className="ps-head">
        <b>Steps of an analytics task</b>
        <span className="muted">Built in</span>
      </div>
      {wrong && <p className="ps-error err-text">{wrong.message}</p>}
      {data?.scheme && <PipelineGraph scheme={data.scheme} />}
    </Group>
  );
}

/** What new pipelines start with, as the file says it now. */
function SchemeView({ active }: { active: boolean }) {
  // The agents count too: a step is checked against its agent.
  const { data, error } = useAgentFiles(forCode, active);
  const wrong = error ?? data?.error;
  const step = data?.error?.step;
  return (
    <Group footer="Tasks already started keep their steps">
      <div className="ps-head">
        <b>Steps</b>
        <code>~/.jirmux/pipeline.toml</code>
        <span className="muted">Edited by hand for now</span>
      </div>
      {wrong && (
        <p className="ps-error err-text">
          {!error && step
            ? `Step \`${step}\`: ${wrong.message}`
            : wrong.message}
        </p>
      )}
      {data?.scheme && <PipelineGraph scheme={data.scheme} />}
    </Group>
  );
}
