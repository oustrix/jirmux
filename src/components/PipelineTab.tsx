import { type ReactNode, useContext, useState } from "react";
import {
  type Ask as Asks,
  closePipeline,
  continuePipeline,
  handOver,
  type Now,
  pausePipeline,
  type Run,
  type Standing,
  startOver,
  stopPipeline,
} from "../api";
import { tokens } from "../chatStatus";
import { confirmClosePipeline } from "../dialog";
import { agentName, spent, total } from "../pipeline";
import { ChatSwitch } from "./ChatSwitcher";
import PipelineGraph from "./PipelineGraph";
import {
  type Ask,
  OpenChat,
  offerCard,
  PanelErrors,
  PanelLoading,
  type PanelProps,
  reposCard,
  StepPanel,
  solutionCard,
  toFactory,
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
  const { view } = panel.loaded;
  const [chosen, setChosen] = useState<string | null>(null);

  if (!view) return <PanelLoading {...panel} />;

  const { run, now } = view;
  const over = (
    <button
      type="button"
      disabled={control.busy || answer.busy || view.can_start !== null}
      onClick={() =>
        void control.run(async () => {
          await startOver(issue);
          answered(solutionCard(key));
          setChosen(null);
        })
      }
    >
      Start over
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
  const errors = <PanelErrors {...panel} />;
  const factory = (
    <button
      type="button"
      className="primary"
      title={
        issue.kind === "analytics"
          ? "To a text for Jira: an Analyst researches the task, and you accept what it brings"
          : "To a ready branch: jirmux accepts the solution by itself when it leaves nothing for you to decide"
      }
      // The answer on its way may be the approval.
      disabled={control.busy || answer.busy || view.hand_over !== "rule"}
      onClick={() =>
        void control.run(async () => {
          if (view.other_kind) {
            // What was begun on its card is of steps that go.
            await handOver(issue, false);
            return answered(solutionCard(key));
          }
          await toFactory(issue, run?.solution_version ?? 0, run === null);
        })
      }
    >
      To factory
    </button>
  );
  if (!run || !now)
    return (
      <>
        <div className="pl-bar">
          <b>Factory</b>
          <span className="pl-space" />
          {view.error !== null && close}
        </div>
        {errors}
        <div className="tab-pad">
          <div>
            {issue.kind === "analytics"
              ? "An Analyst starts from the task's analysis, looks for what is connected and how it is used, and writes the analytics. You talk the open points over in its chat, and copy the text into Jira. No code is written."
              : "An Architect proposes a solution from the task's analysis. When it leaves nothing for you to decide, or once you approve it, an Implementer writes the code in the task's worktrees; its tests and the code are checked, and what is found is put right."}
          </div>
          <div className="pl-acts">{factory}</div>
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
      <Header run={run} now={now} control={control} close={close}>
        {view.hand_over === "rule" && factory}
      </Header>
      {errors}
      <Requests run={run} onOpenChat={props.onOpenChat} />
      {run.approved === null && (
        <div className="pl-line">
          {over}
          <span className="muted">
            {view.can_start ??
              (view.other_kind
                ? "the kind of the task has changed: it gets other steps"
                : "with the current agents and steps")}
          </span>
        </div>
      )}
      {run.task_changed && (
        <div className="pl-line pl-warn">
          {view.research
            ? "⚠ The task has changed since you accepted the research: start over, or tell the Analyst in its chat"
            : "⚠ The task has changed since the solution was approved"}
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
          onAnswered={(card, sentBack) => {
            answered(card, sentBack);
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
  children,
}: {
  run: Run;
  now: Now;
  control: Ask;
  close: ReactNode;
  /** More buttons. */
  children: ReactNode;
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
      <b>Factory</b>
      <span className={`pl-state ${state}`}>{STANDING[state]}</span>
      {now.can_continue && run.paused && state !== "paused" && (
        <span className="muted">paused: nothing new starts</span>
      )}
      <span className="pl-space" />
      <span className="muted">
        {spent(sum.seconds)} · {tokens(sum.tokens)} tokens
      </span>
      {children}
      {now.can_pause && button("Pause", pausePipeline)}
      {now.can_continue && button("Continue", continuePipeline)}
      {now.can_stop && button("Stop", stopPipeline)}
      {close}
    </div>
  );
}
