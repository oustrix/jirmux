import { useEffect, useRef, useState } from "react";
import {
  type PipelineSettings,
  pipelineScheme,
  setPipelineSettings,
} from "../../api";
import { usePoll } from "../../usePoll";
import { useSerialSave } from "../../useSerialSave";
import PipelineGraph from "../PipelineGraph";
import { afterAgentWrites } from "./agentWrites";
import "./PipelineSection.css";
import { Group, type PaneProps, Row, SaveMark, Toggle } from "./ui";

/** The file is edited by hand meanwhile. */
const FILE_MS = 5_000;

type Limit = "tasks" | "architects";
const LIMITS: [Limit, string][] = [
  ["tasks", "Tasks after approval"],
  ["architects", "Architects"],
];
/** Null for anything but a whole number the backend takes. */
const parse = (text: string) =>
  /^[1-9]$/.test(text.trim()) ? Number(text) : null;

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
    if (
      next.auto === was.auto &&
      next.tasks === was.tasks &&
      next.architects === was.architects
    )
      return;
    target.current = next;
    submit(next);
  };
  const commitLimits = () =>
    commit({
      tasks: parse(text.tasks) ?? target.current.tasks,
      architects: parse(text.architects) ?? target.current.architects,
    });

  // Leaving takes the field away without a blur.
  const leave = useRef(commitLimits);
  leave.current = commitLimits;
  useEffect(() => {
    if (active) return () => leave.current();
  }, [active]);

  const bad = LIMITS.some(([limit]) => parse(text[limit]) === null);
  return (
    <>
      <Group>
        <Row
          id="pipeline.auto"
          label="Start by itself"
          hint="After a successful analysis"
          highlight={highlight}
        >
          <SaveMark status={status} message={error?.message} />
          <Toggle
            label="Start by itself"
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
          {bad && <span className="err-text">Whole numbers from 1 to 9</span>}
          {LIMITS.map(([limit, label]) => (
            <label key={limit} className="ps-limit">
              {label}
              <input
                inputMode="numeric"
                aria-invalid={parse(text[limit]) === null}
                value={text[limit]}
                onChange={(e) =>
                  setText((t) => ({ ...t, [limit]: e.target.value }))
                }
                onBlur={commitLimits}
                onKeyDown={(e) => e.key === "Enter" && commitLimits()}
              />
            </label>
          ))}
        </Row>
      </Group>
      <SchemeView active={active} />
    </>
  );
}

/** What new pipelines start with, as the file says it now. */
function SchemeView({ active }: { active: boolean }) {
  // The agents count too: a step is checked against its agent.
  const { data, error } = usePoll(
    () => afterAgentWrites(pipelineScheme),
    FILE_MS,
    { active },
  );
  const wrong = error ?? data?.error;
  const step = data?.error?.step;
  return (
    <Group footer="Tasks already started keep their pipeline">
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
