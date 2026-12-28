import {
  type ReactNode,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  type Ask as Asks,
  acceptFindings,
  addPipelineRepos,
  approveSolution,
  closePipeline,
  continuePipeline,
  dropOffer,
  type Issue,
  type Now,
  type PipelineView,
  type PipeStep,
  pausePipeline,
  type RepoDone,
  type Run,
  refusePipelineRepos,
  retryStep,
  type Standing,
  type StepNow,
  type StepRun,
  sendBackSolution,
  sendFindings,
  startPipeline,
  stopPipeline,
  type TestCheck,
  type TestPlan,
  type Verdict,
  type WaitsFor,
  type WantedRepo,
} from "../api";
import { tokens } from "../chatStatus";
import { confirmClosePipeline } from "../dialog";
import {
  agentName,
  cardsFor,
  joined,
  keptOf,
  moment,
  solutionStep,
  spent,
  startsNext,
  stateOf,
  testPlan,
  total,
  workedFor,
} from "../pipeline";
import { usePipeline } from "../usePipelines";
import { useWork } from "../useWork";
import ApprovalCard, { forgetDraft, Questions } from "./ApprovalCard";
import { ChatSwitch } from "./ChatSwitcher";
import ErrorBanner from "./ErrorBanner";
import JiraHtml from "./JiraHtml";
import PipelineGraph from "./PipelineGraph";
import "./Pipeline.css";

interface Props {
  issue: Issue;
  onOpenChat: (id: string) => void;
  onOpenAnalysis: () => void;
  onOpenDiff: () => void;
  onOpenPulls: () => void;
}

/** What agents do with the task, step by step, and what they ask the user. */
export default function PipelineTab(props: Props) {
  // What is loaded, chosen and asked is of one task.
  return <Pipeline key={props.issue.key} {...props} />;
}

/** The card of the solution to approve. */
const solutionCard = (key: string) => `pipeline-solution/${key}`;
const offerCard = (key: string) => `pipeline-offer/${key}`;
/** The card of the repositories a step asks for. */
const reposCard = (key: string, step: string, repos: WantedRepo[]) =>
  `pipeline-repos/${key}/${step}/${repos.map((r) => r.name).join(",")}`;

type Loaded = ReturnType<typeof usePipeline>;
const nothing = () => {};

/** One request at a time. It is over only when the view that follows it is
 * here: until then its button would send it again. */
function useAsk(key: string, { readAt, error, reload }: Loaded) {
  const work = useWork(key, nothing);
  const { busy } = work;
  const [old, setOld] = useState<Date | null>(null);
  // During the render: the buttons are not on for a moment in between.
  const [had, setHad] = useState(busy);
  if (had !== busy) {
    setHad(busy);
    if (!busy) setOld(readAt);
  }
  const was = useRef(busy);
  // Not when the job ends: the tab may have been left and opened again.
  useLayoutEffect(() => {
    if (was.current && !busy) reload();
    was.current = busy;
  }, [busy, reload]);
  const awaited = old !== null && old === readAt && error === null;
  return { ...work, busy: busy || awaited };
}
type Ask = ReturnType<typeof useAsk>;

function AskError({ ask: { error, dismiss } }: { ask: Ask }) {
  if (!error) return null;
  const message =
    error.code === "plan_changed"
      ? "The plan has changed, please check again"
      : error.message;
  return (
    <ErrorBanner message={message} detail={error.detail} onDismiss={dismiss} />
  );
}

function Pipeline(props: Props) {
  const { issue } = props;
  const { key } = issue;
  const loaded = usePipeline(key);
  const { view, error, reload } = loaded;
  /** Start, Close, Pause, Continue and Stop. The last three are not held up by
   * a slow approval; Start and Close would race with it. */
  const control = useAsk(`pipeline-control/${key}`, loaded);
  /** The answers to a step. */
  const answer = useAsk(`pipeline-answer/${key}`, loaded);
  const [chosen, setChosen] = useState<string | null>(null);
  /** The version of the solution seen first on a card, by the card's id. */
  const [opened, setOpened] = useState<Record<string, number>>({});
  const answered = (card: string) => {
    forgetDraft(card);
    setOpened(({ [card]: _, ...others }) => others);
  };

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
          control={control}
          answer={answer}
          opened={opened}
          onOpened={(card, version) =>
            setOpened((all) => ({ ...all, [card]: version }))
          }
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

interface StepProps extends Props {
  view: PipelineView;
  run: Run;
  now: Now;
  step: PipeStep;
  control: Ask;
  answer: Ask;
  opened: Record<string, number>;
  onOpened: (card: string, version: number) => void;
  /** The backend took the answer, given on this card if on any. */
  onAnswered: (card?: string) => void;
}

/** What a step asks, does or has brought. */
function StepPanel(p: StepProps) {
  const { view, run, step, answer } = p;
  const s = run.steps[step.id];
  if (!s) return null;
  const { key } = run.issue;
  const { offered } = run;
  const architect = solutionStep(run);
  const proposal = architect && run.steps[architect.id];
  const next = joined(startsNext(run)) || "the next step";
  const discuss = proposal?.chat && (
    <OpenChat id={proposal.chat} name="Discuss in chat" {...p} />
  );

  /** Sends an answer given on a card, which is then over. */
  const send = (card: string, ask: () => Promise<void>) =>
    void answer.run(async () => {
      await ask();
      p.onAnswered(card);
    });
  const seen = (card: string) => ({
    version: run.solution_version,
    opened: p.opened[card],
    onOpened: (version: number) => p.onOpened(card, version),
  });

  if (step.kind === "approval" && s.state === "needs_you" && proposal) {
    const card = solutionCard(key);
    const { result } = proposal;
    const proposed = result?.kind === "solution" ? result : null;
    return (
      <ApprovalCard
        key={card}
        id={card}
        {...seen(card)}
        title={`${agentName(run, architect)} proposes a solution`}
        meta={effort(proposal, p.now.steps[architect.id])}
        cards={cardsFor(view.cards, proposed?.repos ?? [], run.places)}
        html={view.solution_html}
        questions={proposed?.questions}
        // Paused, nothing starts by an approval.
        then={
          run.paused ? `${next} starts once you continue` : `starts ${next}`
        }
        busy={answer.busy || p.control.busy}
        approve={run.paused ? "Approve" : "Approve and start"}
        onApprove={(choices) =>
          send(card, () => approveSolution(key, run.solution_version, choices))
        }
        reply={{
          label: "Send back",
          hint: "What should be different?",
          needed: true,
          onSend: (text) => send(card, () => sendBackSolution(key, text)),
        }}
      >
        {discuss}
      </ApprovalCard>
    );
  }

  if (s.why?.kind === "repos") {
    const { repos } = s.why;
    const card = reposCard(key, step.id, repos);
    return (
      <ApprovalCard
        key={card}
        id={card}
        title={`${agentName(run, step)} needs ${repos.length > 1 ? "more repositories" : "one more repository"}`}
        meta={effort(s, p.now.steps[step.id])}
        cards={cardsFor(view.cards, repos, run.places)}
        then={`${agentName(run, step)} goes on`}
        busy={answer.busy || p.control.busy}
        approve="Add"
        onApprove={(choices) =>
          send(card, () => addPipelineRepos(key, step.id, choices))
        }
        reply={{
          label: "Refuse",
          hint: "Why, or what to do instead (may be empty)",
          needed: false,
          onSend: (text) =>
            send(card, () => refusePipelineRepos(key, step.id, text)),
        }}
      >
        {s.chat && <OpenChat id={s.chat} {...p} />}
      </ApprovalCard>
    );
  }

  const offer = offerCard(key);
  return (
    <>
      {offered && step.id === architect?.id && (
        <ApprovalCard
          key={offer}
          id={offer}
          {...seen(offer)}
          title={`${agentName(run, architect)} offers a new solution`}
          cards={cardsFor(view.cards, offered.repos, run.places)}
          kept={keptOf(view.cards, offered.repos, run.places)}
          html={view.offered_html}
          questions={offered.questions}
          then={`${next} gets it in place of the approved one`}
          busy={answer.busy || p.control.busy}
          approve="Approve the new solution"
          onApprove={(choices) =>
            send(offer, () =>
              approveSolution(key, run.solution_version, choices),
            )
          }
        >
          <button
            type="button"
            disabled={answer.busy || p.control.busy}
            onClick={() => send(offer, () => dropOffer(key))}
          >
            Keep the old one
          </button>
          {discuss}
        </ApprovalCard>
      )}
      <Plain {...p} s={s} />
    </>
  );
}

/** "4m · 310k tokens" */
const effort = (s: StepRun, live: StepNow) =>
  [
    s.worked > 0 || live.turn_since !== null
      ? spent(workedFor(s, live, Date.now() / 1000))
      : "",
    s.tokens > 0 ? `${tokens(s.tokens)} tokens` : "",
  ]
    .filter(Boolean)
    .join(" · ");

function OpenChat({
  id,
  name = "Open chat",
  primary,
  onOpenChat,
}: {
  id: string;
  name?: string;
  primary?: boolean;
  onOpenChat: (id: string) => void;
}) {
  return (
    <button
      type="button"
      className={primary ? "primary" : undefined}
      onClick={() => onOpenChat(id)}
    >
      {name}
    </button>
  );
}

/** A step that asks for no worktrees. */
function Plain(p: StepProps & { s: StepRun }) {
  const { run, step, s, view } = p;
  const live = p.now.steps[step.id];
  const time = Date.now() / 1000;
  const ready = step.kind === "ready" && s.state === "done";
  const meta = [
    agentName(run, step),
    ready ? "" : stateOf(s, live),
    effort(s, live),
    s.finished_at !== null ? `finished ${moment(s.finished_at, time)}` : "",
  ];
  return (
    <section
      className={`pl-panel${live.needs_you ? " needs_you" : ""}`}
      aria-label={step.name}
    >
      <div className="pl-top">
        <h3>{ready ? "Ready for you" : step.name}</h3>
        <span className="muted">{meta.filter(Boolean).join(" · ")}</span>
      </div>
      <Situation {...p} time={time} />
      {step.kind === "approval" && s.state === "done" && <Places run={run} />}
      {step.kind === "agent" && <Result view={view} step={step} s={s} />}
      {ready && <Summary run={run} view={view} />}
    </section>
  );
}

const WAITS_FOR: Record<WaitsFor, string> = {
  before: "Starts when the steps before it are done.",
  test_plan:
    "Has finished but for the test plan: goes on by itself once the plan is there.",
  task_done: "The task is done in Jira: the step does not start.",
  continue: "The pipeline is paused: the step starts once you continue.",
  turn: "Waits for its turn: other tasks are at work, or the usage limit is reached.",
};

/** Why the step stands where it does, and the buttons that lead on. */
function Situation(p: StepProps & { s: StepRun; time: number }) {
  const { run, step, s, time } = p;
  const live = p.now.steps[step.id];
  const { key } = run.issue;
  const { why } = s;
  const gone = why?.kind === "chat_deleted";
  const chat = (primary = false) =>
    s.chat && !gone && <OpenChat id={s.chat} primary={primary} {...p} />;
  const retry = (name = "Try again") => (
    <button
      type="button"
      className={name === "Try again" ? "primary" : undefined}
      disabled={p.answer.busy || p.control.busy}
      onClick={() =>
        void p.answer.run(async () => {
          await retryStep(key, step.id);
          p.onAnswered();
        })
      }
    >
      {name}
    </button>
  );
  const goOn = (
    <button
      type="button"
      className="primary"
      disabled={p.control.busy}
      onClick={() => void p.control.run(() => continuePipeline(key))}
    >
      Continue
    </button>
  );
  const say = (text: ReactNode, buttons?: ReactNode) => (
    <>
      {text && <p>{text}</p>}
      <div className="pl-acts">{buttons}</div>
    </>
  );
  const who = agentName(run, step) || "The step";
  const againOrChat = (
    <>
      {retry()}
      {chat()}
    </>
  );
  const goOnOrChat = (
    <>
      {goOn}
      {chat()}
    </>
  );

  if (s.state === "waiting")
    return say(live.waits_for && WAITS_FOR[live.waits_for], chat());
  if (s.state === "working")
    return say(
      live.silent
        ? `Nothing was heard from ${who} for 10 minutes or more: see in its chat what it does.`
        : `${who} is at work. You can write to it at any time.`,
      <>
        {chat(true)}
        {step.kind === "agent" && step.result === "code" && (
          <button type="button" onClick={p.onOpenDiff}>
            Open Diff
          </button>
        )}
      </>,
    );
  if (s.state === "done") {
    if (step.kind === "analysis")
      return say(
        null,
        <button type="button" onClick={p.onOpenAnalysis}>
          Open Analysis
        </button>,
      );
    if (step.kind === "ready")
      return say(
        null,
        <>
          <button type="button" className="primary" onClick={p.onOpenPulls}>
            Open Pull requests
          </button>
          <button type="button" onClick={p.onOpenDiff}>
            Open Diff
          </button>
        </>,
      );
    return say(s.accepted && "You accepted what was found as it is.", chat());
  }
  switch (why?.kind) {
    case "tests": {
      const settle = (
        name: string,
        ask: (key: string, step: string) => Promise<void>,
        primary = false,
      ) => (
        <button
          type="button"
          className={primary ? "primary" : undefined}
          disabled={p.answer.busy || p.control.busy}
          onClick={() =>
            void p.answer.run(async () => {
              await ask(key, step.id);
              p.onAnswered();
            })
          }
        >
          {name}
        </button>
      );
      return say(
        "Not every point of the test plan is checked by a test that passes. Once the code is changed, all is checked again.",
        <>
          {settle("Send to the Implementer", sendFindings, true)}
          {retry("Check again")}
          {settle("Accept as it is", acceptFindings)}
          {chat()}
        </>,
      );
    }
    case "question":
      return say(
        `${who} has a question, or has stopped without a result. Read its chat and reply there: the step goes on with your answer.`,
        chat(true),
      );
    case "no_block":
      return say(
        `${who} has not told its result in the form jirmux can read, though it was asked again.`,
        againOrChat,
      );
    case "failed":
      return say(<span className="pl-err">{why.message}</span>, againOrChat);
    case "chat_deleted":
      return say(
        "The chat was deleted. Try again starts a new one, which is told everything anew.",
        retry(),
      );
    case "limit": {
      const at = moment(why.until, time);
      return say(
        run.paused
          ? `The usage limit is reached until ${at}, and the pipeline is paused: it waits for Continue.`
          : `The usage limit is reached. The step goes on by itself at ${at}.`,
        <>
          {retry("Try now")}
          {chat()}
        </>,
      );
    }
    case "restarted":
      return say(`jirmux was closed while ${who} worked.`, goOnOrChat);
    case "stopped":
      // One stopped in its chat, not here, is not what Continue is about.
      return s.state === "needs_you"
        ? say(`${who} was stopped in its chat.`, againOrChat)
        : say(`You stopped ${who}.`, goOnOrChat);
    default:
      return say("The step waits for you.", againOrChat);
  }
}

function Places({ run }: { run: Run }) {
  if (run.places.length === 0) return null;
  return (
    <>
      <h4>Worktrees</h4>
      <ul>
        {run.places.map((place) => (
          <li key={place.repo}>
            <b>{place.repo}</b>: <code>{place.path}</code>
          </li>
        ))}
      </ul>
    </>
  );
}

function Result({
  view,
  step,
  s: { result },
}: {
  view: PipelineView;
  step: PipeStep;
  s: StepRun;
}) {
  switch (result?.kind) {
    case "solution": {
      const open = !view.run?.approved && result.questions.length > 0;
      return (
        <>
          {view.run?.offered && <h4>The approved solution</h4>}
          {open && <Questions all={result.questions} />}
          {view.solution_html !== null && (
            <JiraHtml html={view.solution_html} />
          )}
        </>
      );
    }
    case "text":
      return <JiraHtml html={view.text_html[step.id] ?? ""} />;
    case "code":
      return <Done repos={result.repos} />;
    case "test_plan":
      return <Points plan={result} />;
    case "test_check":
      return (
        <Points
          plan={(view.run && testPlan(view.run)) ?? NO_PLAN}
          check={result}
        />
      );
    default:
      return null;
  }
}

const NO_PLAN: TestPlan = { points: [], text: "" };
const VERDICT: Record<Verdict, string> = {
  passed: "✓ passed",
  failed: "✕ failed",
  missing: "✕ no test",
};

/** What the unit tests must check and, with `check`, whether they do. */
function Points({ plan, check }: { plan: TestPlan; check?: TestCheck }) {
  const repos = [...new Set(plan.points.map((p) => p.repo))];
  return (
    <>
      {plan.points.length === 0 && (
        <p className="muted">Unit tests have nothing to check here.</p>
      )}
      {repos.map((repo) => (
        <section key={repo} className="pl-points">
          <h4>Unit tests of {repo}</h4>
          <ol>
            {plan.points
              .filter((p) => p.repo === repo)
              .map((p) => {
                const found = check?.points.find((c) => c.id === p.id);
                return (
                  <li key={p.id} value={p.id}>
                    {found && (
                      <b className={found.verdict}>{VERDICT[found.verdict]} </b>
                    )}
                    {p.check}
                    {!found && p.why && (
                      <span className="muted"> · {p.why}</span>
                    )}
                    {found?.test && (
                      <>
                        {" "}
                        · <code>{found.test}</code>
                      </>
                    )}
                    {found?.note && (
                      <span className="muted"> · {found.note}</span>
                    )}
                  </li>
                );
              })}
          </ol>
        </section>
      ))}
      {check && check.failures.length > 0 && (
        <>
          <h4>Fails too</h4>
          <ul>
            {check.failures.map((f, i) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: an agent may say the same twice
              <li key={i}>{f}</li>
            ))}
          </ul>
        </>
      )}
      {plan.text.trim() && (
        <>
          <h4>What unit tests cannot check</h4>
          <p>{plan.text}</p>
        </>
      )}
    </>
  );
}

function Done({ repos }: { repos: RepoDone[] }) {
  const apart = repos.filter((r) => r.deviations.length > 0);
  return (
    <>
      <h4>What was done</h4>
      <ul>
        {repos.map((r) => (
          <li key={r.repo}>
            <b>{r.repo}</b>: {r.done}
          </li>
        ))}
      </ul>
      {apart.length > 0 && (
        <>
          <h4>Different from the solution</h4>
          <ul>
            {apart.flatMap((r) =>
              r.deviations.map((d, i) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: an agent may say the same twice
                <li key={`${r.repo} ${i}`}>
                  <b>{r.repo}</b>: {d}
                </li>
              )),
            )}
          </ul>
        </>
      )}
    </>
  );
}

/** What decides whether to push. */
function Summary({ run, view }: { run: Run; view: PipelineView }) {
  const repos = run.scheme.steps.flatMap(({ id }) => {
    const result = run.steps[id]?.result;
    return result?.kind === "code" ? result.repos : [];
  });
  const plan = testPlan(run);
  const checked = run.scheme.steps
    .map(({ id }) => run.steps[id])
    .find((s) => s?.result?.kind === "test_check");
  return (
    <>
      {repos.length > 0 && <Done repos={repos} />}
      {checked?.accepted && (
        <p className="pl-warn">You accepted what the check found as it is.</p>
      )}
      {plan && checked?.result?.kind === "test_check" && (
        <Points plan={plan} check={checked.result} />
      )}
      {view.solution_html !== null && (
        <>
          <h4>The solution</h4>
          <JiraHtml html={view.solution_html} />
        </>
      )}
    </>
  );
}
