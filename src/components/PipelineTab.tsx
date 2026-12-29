import { type ReactNode, useContext, useState } from "react";
import {
  type Ask as Asks,
  closePipeline,
  continuePipeline,
  type Now,
  pausePipeline,
  type Run,
  type Standing,
  startPipeline,
  stopPipeline,
} from "../api";
import { tokens } from "../chatStatus";
import { confirmClosePipeline } from "../dialog";
import { agentName, spent, total } from "../pipeline";
import { ChatSwitch } from "./ChatSwitcher";
import ErrorBanner from "./ErrorBanner";
import PipelineGraph from "./PipelineGraph";
import {
  type Ask,
  AskError,
  OpenChat,
  offerCard,
  type PanelProps,
  reposCard,
  StepPanel,
  solutionCard,
  usePipelinePanel,
} from "./PipelinePanel";
import "./Pipeline.css";

/** What agents do with the task, step by step, and what they ask the user. */
export default function PipelineTab(props: PanelProps) {
  // What is loaded, chosen and asked is of one task.
  return <Pipeline key={props.issue.key} {...props} />;
}

function Pipeline(props: PanelProps) {
  const { issue } = props;
  const { key } = issue;
  const panel = usePipelinePanel(key);
  const { control, answer, answered } = panel;
  const { view, error, reload } = panel.loaded;
  const [chosen, setChosen] = useState<string | null>(null);

  if (!view)
    return error ? (
      <div className="tab-pad">
        <ErrorBanner message={error.message} />
        <button type="button" onClick={reload}>
          Retry
        </button>
      </div>
    ) : (
      <div className="tab-pad muted">Loading…</div>
    );

  const { run, now } = view;
  const start = (again: boolean) => (
    <button
      type="button"
      className={again ? undefined : "primary"}
      disabled={control.busy || answer.busy || view.can_start !== null}
      onClick={() =>
        void control.run(async () => {
          await startPipeline(issue, again);
          answered(solutionCard(key));
          setChosen(null);
        })
      }
    >
      {again ? "Start over" : "Start"}
    </button>
  );
  const close = (
    <button
      type="button"
      disabled={control.busy || answer.busy}
      onClick={() =>
        void control.run(async () => {
          if (!(await confirmClosePipeline(key))) return;
          await closePipeline(key);
          answered(solutionCard(key));
          answered(offerCard(key));
          for (const [id, { why }] of Object.entries(run?.steps ?? {}))
            if (why?.kind === "repos") answered(reposCard(key, id, why.repos));
          setChosen(null);
        })
      }
    >
      Close
    </button>
  );
  const errors = (
    <>
      {error && <ErrorBanner message={error.message} />}
      {view.error !== null && <ErrorBanner message={view.error} />}
      <AskError ask={control} />
      <AskError ask={answer} />
    </>
  );
  if (!run || !now)
    return (
      <>
        <div className="pl-bar">
          <b>Pipeline</b>
          <span className="pl-space" />
          {view.error !== null && close}
        </div>
        {errors}
        <div className="tab-pad">
          <div>
            An Architect proposes a solution from the task's analysis. Once you
            approve it, an Implementer writes the code in the task's worktrees,
            and Unit QA plans what its unit tests must check and checks them.
          </div>
          {start(false)}
          {view.can_start !== null && (
            <div className="muted">{view.can_start}</div>
          )}
        </div>
      </>
    );

  const steps = run.scheme.steps;
  const step =
    steps.find((s) => s.id === chosen) ?? steps.find((s) => s.id === now.step);
  return (
    <>
      <Header run={run} now={now} control={control} close={close} />
      {errors}
      <Requests run={run} onOpenChat={props.onOpenChat} />
      {run.approved === null && (
        <div className="pl-line">
          {start(true)}
          <span className="muted">
            {view.can_start ?? "with the current agents and pipeline"}
          </span>
        </div>
      )}
      {run.task_changed && (
        <div className="pl-line pl-warn">
          ⚠ The task has changed since the solution was approved
        </div>
      )}
      <PipelineGraph
        scheme={run.scheme}
        at={{ run, now }}
        selected={step?.id ?? null}
        onSelect={setChosen}
      />
      {step && (
        <StepPanel
          key={step.id}
          {...props}
          view={view}
          run={run}
          now={now}
          step={step}
          {...panel}
          // The tab moves on to what comes next.
          onAnswered={(card) => {
            if (card !== undefined) answered(card);
            setChosen((c) => (c === step.id ? null : c));
          }}
        />
      )}
    </>
  );
}

const STANDING: Record<Standing, string> = {
  needs_you: "● needs you",
  working: "● working",
  ready: "✓ ready",
  paused: "paused",
  interrupted: "● interrupted",
  waiting: "waiting",
};

const ASKS: Record<Asks, string> = {
  permission: "asks for a permission",
  question: "has a question",
  plan: "proposes a plan",
};

/** What the agents at work wait for in their chats: the run does not know. */
function Requests({
  run,
  onOpenChat,
}: {
  run: Run;
  onOpenChat: (id: string) => void;
}) {
  const { chats } = useContext(ChatSwitch);
  return run.scheme.steps.map((step) => {
    const id = run.steps[step.id]?.chat;
    const asks = chats.find(
      (c) => c.id === id && c.state === "needs_you",
    )?.asks;
    if (!id || !asks) return null;
    return (
      <div key={step.id} className="pl-line pl-warn">
        <span>{`${agentName(run, step)} ${ASKS[asks]}`}</span>
        <OpenChat id={id} onOpenChat={onOpenChat} />
      </div>
    );
  });
}

function Header({
  run,
  now,
  control,
  close,
}: {
  run: Run;
  now: Now;
  control: Ask;
  close: ReactNode;
}) {
  const { key } = run.issue;
  const state = now.standing;
  const sum = total(run, now.steps, Date.now() / 1000);
  const button = (name: string, ask: (key: string) => Promise<void>) => (
    <button
      type="button"
      disabled={control.busy}
      onClick={() => void control.run(() => ask(key))}
    >
      {name}
    </button>
  );
  return (
    <div className="pl-bar">
      <b>Pipeline</b>
      <span className={`pl-state ${state}`}>{STANDING[state]}</span>
      {now.can_continue && run.paused && state !== "paused" && (
        <span className="muted">paused: nothing new starts</span>
      )}
      <span className="pl-space" />
      <span className="muted">
        {spent(sum.seconds)} · {tokens(sum.tokens)} tokens
      </span>
      {now.can_pause && button("Pause", pausePipeline)}
      {now.can_continue && button("Continue", continuePipeline)}
      {now.can_stop && button("Stop", stopPipeline)}
      {close}
    </div>
  );
}
