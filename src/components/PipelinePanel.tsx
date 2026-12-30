import { type ReactNode, useLayoutEffect, useRef, useState } from "react";
import {
  acceptFindings,
  acceptResearch,
  addPipelineRepos,
  approveSolution,
  changeDecision,
  checkAgain,
  continuePipeline,
  dropOffer,
  goOnWithData,
  handOver,
  type Issue,
  loopOn,
  type Now,
  type PipelineView,
  type PipeStep,
  type RepoDone,
  type ResearchPoint,
  type Run,
  refusePipelineRepos,
  retryStep,
  type StepNow,
  type StepResult,
  type StepRun,
  sendBackSolution,
  sendFindings,
  settleDisputes,
  skipReview,
  type Verdict,
  type WaitsFor,
  type WantedRepo,
} from "../api";
import { tokens } from "../chatStatus";
import type { ApiError } from "../errors";
import {
  agentName,
  cardsFor,
  holdLine,
  isClear,
  joined,
  keptOf,
  moment,
  researchStep,
  solutionStep,
  spent,
  startsNext,
  stateOf,
  withPicks,
  workedFor,
} from "../pipeline";
import { plural } from "../plural";
import { usePipeline } from "../usePipelines";
import { useWork } from "../useWork";
import ApprovalCard, {
  begun,
  forgetDraft,
  Parts,
  Questions,
} from "./ApprovalCard";
import { Commanded, CommandResult } from "./CommandPanel";
import { TakenDecisions } from "./Decisions";
import ErrorBanner from "./ErrorBanner";
import JiraHtml from "./JiraHtml";
import ResearchBody, { draftAbout, ForJira } from "./ResearchBody";
import {
  loopLine,
  Reviewed,
  ReviewResult,
  roundLine,
  stageLine,
} from "./ReviewPanel";
import { OnStand, StandResult } from "./StandPanel";
import "./Pipeline.css";

export interface PanelProps {
  issue: Issue;
  onOpenChat: (id: string) => void;
  onOpenAnalysis: () => void;
  onOpenDiff: () => void;
  onOpenPulls: () => void;
}

/** The card of the solution to approve. */
export const solutionCard = (key: string) => `pipeline-solution/${key}`;
/** Where the run stands, as the board and the tab both know it. */
interface Seen {
  solution_version: number;
  other_kind: boolean;
}
/** Hands the task over, unless jirmux would pass over what the user has chosen
 * or written on the card of its solution. Without one, a draft is of a closed
 * pipeline, and one of a run of another kind goes with it. `replaceBroken`: also in place of a run that cannot be read. */
export async function toFactory(
  issue: Issue,
  seen: Seen | undefined,
  replaceBroken = false,
): Promise<void> {
  const card = solutionCard(issue.key);
  const counts = seen && seen.solution_version > 0 && !seen.other_kind;
  const left = counts ? begun(card) : null;
  if (left) {
    const message =
      left === "answer"
        ? "You have begun to answer what its agent proposes: go on in the Factory tab"
        : "You have chosen where its worktrees come from: approve the solution yourself, or choose the default again on its card";
    throw { code: "error", message } satisfies ApiError;
  }
  await handOver(issue, replaceBroken);
  if (seen?.other_kind) forgetDraft(card);
}
export const offerCard = (key: string) => `pipeline-offer/${key}`;
/** The card of the repositories a step asks for. */
export const reposCard = (key: string, step: string, repos: WantedRepo[]) =>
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
export type Ask = ReturnType<typeof useAsk>;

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

type Panel = ReturnType<typeof usePipelinePanel>;

/** In place of a panel whose view is not here yet. */
export function PanelLoading({ loaded: { error, reload } }: Panel) {
  if (!error) return <div className="tab-pad muted">Loading…</div>;
  return (
    <div className="tab-pad">
      <ErrorBanner message={error.message} />
      <button type="button" onClick={reload}>
        Retry
      </button>
    </div>
  );
}

export function PanelErrors({ loaded, control, answer }: Panel) {
  const { view, error } = loaded;
  return (
    <>
      {error && <ErrorBanner message={error.message} />}
      {view?.error && <ErrorBanner message={view.error} />}
      <AskError ask={control} />
      <AskError ask={answer} />
    </>
  );
}

/** What is asked of a pipeline, where its steps are shown. The key must not
 * change while mounted. */
export function usePipelinePanel(key: string) {
  const loaded = usePipeline(key);
  /** To factory, Start over, Close, Pause, Continue and Stop. The last three
   * are not held up by a slow approval; the others would race with it. */
  const control = useAsk(`pipeline-control/${key}`, loaded);
  /** The answers to a step. */
  const answer = useAsk(`pipeline-answer/${key}`, loaded);
  /** The version of the solution seen first on a card, by the card's id. */
  const [opened, setOpened] = useState<Record<string, number>>({});
  const onOpened = (card: string, version: number) =>
    setOpened((all) => ({ ...all, [card]: version }));
  const answered = (card?: string, sentBack = false) => {
    if (card === undefined) return;
    forgetDraft(card, sentBack);
    setOpened(({ [card]: _, ...others }) => others);
  };
  return { loaded, control, answer, opened, onOpened, answered };
}

interface StepProps extends PanelProps {
  view: PipelineView;
  run: Run;
  now: Now;
  step: PipeStep;
  control: Ask;
  answer: Ask;
  opened: Record<string, number>;
  onOpened: (card: string, version: number) => void;
  /** The backend took the answer, given on this card if on any. */
  onAnswered: (card?: string, sentBack?: boolean) => void;
}

/** What a step asks, does or has brought. */
export function StepPanel(p: StepProps) {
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
  const send = (card: string, ask: () => Promise<void>, sentBack = false) =>
    void answer.run(async () => {
      await ask();
      p.onAnswered(card, sentBack);
    });
  const seen = (card: string) => ({
    version: run.solution_version,
    opened: p.opened[card],
    onOpened: (version: number) => p.onOpened(card, version),
  });

  const { research } = view;
  const analyst = researchStep(run);
  const found = analyst && run.steps[analyst.id];
  if (
    step.kind === "approval" &&
    s.state === "needs_you" &&
    found &&
    research &&
    !view.other_kind
  ) {
    const card = solutionCard(key);
    const open = research.points.filter((r) => r.agreed === "").length;
    return (
      <ApprovalCard
        key={card}
        id={card}
        {...seen(card)}
        noun="research"
        title={`${agentName(run, analyst)} has finished the research`}
        meta={effort(found, p.now.steps[analyst.id])}
        body={
          <ResearchBody
            research={research}
            onDiscuss={discussIn(found.chat, p.onOpenChat)}
          />
        }
        then={
          open > 0
            ? `${plural(open, "point")} still open`
            : "every point is settled"
        }
        busy={answer.busy || p.control.busy}
        approve="Accept"
        onApprove={() =>
          send(card, () => acceptResearch(key, run.solution_version))
        }
        reply={{
          label: "Send back",
          hint: "What should be different?",
          needed: true,
          onSend: (text) => send(card, () => sendBackSolution(key, text), true),
        }}
      >
        {found.chat && (
          <OpenChat id={found.chat} name="Discuss in chat" {...p} />
        )}
      </ApprovalCard>
    );
  }

  if (
    step.kind === "approval" &&
    s.state === "needs_you" &&
    proposal &&
    !view.other_kind
  ) {
    const card = solutionCard(key);
    const { result } = proposal;
    const proposed = result?.kind === "solution" ? result : null;
    const handsOver = view.hand_over === "approval";
    // Nothing starts by an approval then, but a hand-over lets it go on.
    const waits = run.paused && !handsOver;
    const approve = proposed?.decisions?.some((d) => !isClear(d))
      ? "Decide"
      : "Approve";
    const answers = waits ? approve : `${approve} and start`;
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
        parts={proposed?.parts}
        decisions={proposed?.decisions}
        hold={view.hold && holdLine(view.hold)}
        then={waits ? `${next} starts once you continue` : `starts ${next}`}
        busy={answer.busy || p.control.busy}
        approve={handsOver ? "To factory" : answers}
        onApprove={(choices, picks) =>
          send(card, () =>
            approveSolution(key, run.solution_version, choices, picks),
          )
        }
        reply={{
          label: "Send back",
          hint: "What should be different?",
          needed: true,
          onSend: (text, picks) => {
            const said = withPicks(text, proposed?.decisions ?? [], picks);
            send(card, () => sendBackSolution(key, said), true);
          },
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
          parts={offered.parts}
          decisions={offered.decisions}
          carried={view.carried}
          then={`${next} gets it in place of the approved one`}
          busy={answer.busy || p.control.busy}
          approve="Approve the new solution"
          onApprove={(choices, picks) =>
            send(offer, () =>
              approveSolution(key, run.solution_version, choices, picks),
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

const discussIn = (chat: string | null, open: (id: string) => void) =>
  chat === null
    ? undefined
    : (point: ResearchPoint) => {
        draftAbout(chat, point);
        open(chat);
      };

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

export function OpenChat({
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
  const settles = {
    busy: p.answer.busy || p.control.busy,
    onSettle: live.can_settle
      ? (fix: number[]) =>
          void p.answer.run(async () => {
            await settleDisputes(run.issue.key, fix);
            p.onAnswered();
          })
      : undefined,
  };
  const meta = [
    agentName(run, step),
    ready ? "" : stateOf(s, live),
    step.kind === "revmux" ? roundLine(run, p.now.max_rounds) : "",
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
      {s.why?.kind === "stored_data" && (
        <ul>
          {s.why.files.map(({ repo, file, sign }) => (
            <li key={`${repo}/${file}`}>
              <b>{repo}</b>: <code>{file}</code>
              <span className="muted"> · {sign}</span>
            </li>
          ))}
        </ul>
      )}
      {step.kind === "approval" && s.state === "done" && <Places run={run} />}
      {(ready || step.id === solutionStep(run)?.id) && <Decided {...p} />}
      {step.kind === "revmux" && <ReviewResult run={run} {...settles} />}
      {ofStand(step) && (
        <StandResult run={run} view={view} step={step.id} {...settles} />
      )}
      {step.kind === "command" && <CommandResult step={step} run={run} />}
      {step.kind === "agent" && (
        <Result view={view} step={step} s={s} onOpenChat={p.onOpenChat} />
      )}
      {ready && <Summary run={run} view={view} />}
    </section>
  );
}

/** A step of Manual QA: nothing of the code hangs on it. */
const ofStand = (step: PipeStep) =>
  step.kind === "agent" &&
  (step.result === "stand_plan" || step.result === "stand_check");

/** The decisions of the approved solution. */
function Decided({ run, answer, control, onAnswered }: StepProps) {
  if (!run.approved) return null;
  const { key } = run.issue;
  return (
    <TakenDecisions
      // What was being changed is over once it is taken.
      key={run.choices.map((c) => c.option).join()}
      solution={run.approved}
      choices={run.choices}
      busy={answer.busy || control.busy}
      onChange={
        run.offered
          ? undefined
          : ({ decision, option }) =>
              void answer.run(async () => {
                const { solution_version } = run;
                await changeDecision(key, solution_version, decision, option);
                onAnswered();
              })
      }
    />
  );
}

const WAITS_FOR: Record<WaitsFor, string> = {
  before: "Starts when the steps before it are done.",
  test_plan:
    "Has finished but for the test plan: goes on by itself once the plan is there.",
  task_done: "The task is done in Jira: the step does not start.",
  continue: "The factory is paused: the step starts once you continue.",
  turn: "Waits for its turn: other tasks or parts are at work, or the usage limit is reached.",
  rule: "jirmux checks whether the solution needs you.",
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
  const act = (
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
  const retry = (name = "Try again") =>
    act(name, retryStep, name === "Try again");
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
  const review = step.kind === "revmux";
  const command = step.kind === "command";
  const who = review
    ? "revmux"
    : command
      ? "the command"
      : agentName(run, step) || "The step";
  const skip = review
    ? act("Go on without a review", skipReview)
    : (command || ofStand(step)) && act("Go on without it", skipReview);
  const againOrChat = (
    <>
      {retry()}
      {skip}
      {chat()}
    </>
  );
  const goOnOrChat = (
    <>
      {goOn}
      {chat()}
    </>
  );

  if (step.kind === "approval" && p.view.other_kind && why)
    return say(
      "The kind of the task has changed, and these steps are not for it. Start over in the Factory tab gives it its own.",
    );
  if (s.state === "waiting")
    return say(live.waits_for && WAITS_FOR[live.waits_for], chat());
  if (s.state === "found")
    return say(
      "Another check is not settled yet: what all of them have found is dealt with at once.",
    );
  if (s.state === "working" && review) return say(stageLine(live.stage));
  if (s.state === "working" && command)
    return say(
      live.stage
        ? `The command runs in ${live.stage[0]}.`
        : "Looks where there are new commits.",
    );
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
    if (step.kind === "ready" && p.view.research) {
      const chat = run.steps[researchStep(run)?.id ?? ""]?.chat;
      return say(
        null,
        chat && <OpenChat id={chat} name="Discuss in chat" {...p} />,
      );
    }
    if (step.kind === "ready")
      return say(
        p.view.moved.length > 0 && (
          <span className="pl-warn">
            Changed since the last check: {p.view.moved.join(", ")}
          </span>
        ),
        <>
          {p.view.moved.length > 0 &&
            act("Check again", (key) => checkAgain(key))}
          <button type="button" className="primary" onClick={p.onOpenPulls}>
            Open Pull requests
          </button>
          <button type="button" onClick={p.onOpenDiff}>
            Open Diff
          </button>
        </>,
      );
    return say(
      (s.accepted && "You accepted what was found as it is.") ||
        (s.skipped &&
          `You let the code go on without ${review ? "a review" : "it"}.`),
      chat(),
    );
  }
  switch (why?.kind) {
    case "no_revmux":
      return say(
        "revmux is not installed, or is not found: the code is not reviewed.",
        againOrChat,
      );
    case "no_tokens":
      return say(
        `The reviews of this task have used ${tokens(run.book.tokens)} tokens, which is all the settings allow. The last commits are not reviewed.`,
        <>
          {act("Review anyway", (key) => loopOn(key), true)}
          {skip}
        </>,
      );
    case "loop":
    case "findings":
    case "command":
    case "stand":
    case "tests":
      return say(
        why.kind === "loop"
          ? loopLine(why.hold, p.now.max_rounds)
          : live.can_settle
            ? "The Implementer does not agree with what is left. Say what is to be fixed all the same."
            : "The check has found what you have to decide about. Once the code is changed, all is checked again.",
        <>
          {live.findings_to &&
            act(`Send to ${live.findings_to}`, sendFindings, !live.can_settle)}
          {live.can_loop && act("Fix by itself again", (key) => loopOn(key))}
          {!review && retry("Check again")}
          {act("Accept as it is", acceptFindings)}
          {chat()}
        </>,
      );
    case "stored_data":
      return say(
        "The code changes stored data. The checks run the code, so look first.",
        <>
          {act("Go on", goOnWithData, true)}
          <button type="button" onClick={p.onOpenDiff}>
            Open Diff
          </button>
          {chat()}
        </>,
      );
    case "question":
      return say(
        `${who} has a question, or has stopped without a result. Read its chat and reply there: the step goes on with your answer.`,
        <>
          {chat(true)}
          {ofStand(step) && skip}
        </>,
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
        <>
          {retry()}
          {ofStand(step) && skip}
        </>,
      );
    case "limit": {
      const at = moment(why.until, time);
      return say(
        run.paused
          ? `The usage limit is reached until ${at}, and the factory is paused: it waits for Continue.`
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
  s: { result, chat, why },
  onOpenChat,
}: {
  view: PipelineView;
  step: PipeStep;
  s: StepRun;
  onOpenChat: (id: string) => void;
}) {
  switch (result?.kind) {
    case "solution": {
      const open = !view.run?.approved && result.questions.length > 0;
      // The one whose text is shown.
      const shown = view.run?.approved ?? result;
      return (
        <>
          {view.run?.offered && <h4>The approved solution</h4>}
          {open && <Questions all={result.questions} />}
          {view.solution_html !== null && (
            <JiraHtml html={view.solution_html} />
          )}
          {shown.parts.length > 0 && <Parts all={shown.parts} />}
        </>
      );
    }
    case "research":
      return (
        view.research && (
          <ResearchBody
            research={view.research}
            onDiscuss={discussIn(
              why?.kind === "chat_deleted" ? null : chat,
              onOpenChat,
            )}
          />
        )
      );
    case "text":
      return <JiraHtml html={view.text_html[step.id] ?? ""} />;
    case "code":
      return <Done repos={result.repos} />;
    case "test_plan":
    case "test_check":
      return <Points result={result} />;
    default:
      return null;
  }
}

const VERDICT: Record<Verdict, string> = {
  passed: "✓ passed",
  failed: "✕ failed",
  missing: "✕ no test",
};

/** What the unit tests must check, or whether they do. */
function Points({
  result,
}: {
  result: Extract<StepResult, { kind: "test_plan" | "test_check" }>;
}) {
  const { points } = result;
  const repos = [...new Set(points.map((p) => p.repo))];
  return (
    <>
      {points.length === 0 && (
        <p className="muted">Unit tests have nothing to check here.</p>
      )}
      {repos.map((repo) => (
        <section key={repo} className="pl-points">
          <h4>Unit tests of {repo}</h4>
          <ol>
            {points
              .filter((p) => p.repo === repo)
              .map((p) => (
                <li key={p.id} value={p.id}>
                  {"verdict" in p ? (
                    <>
                      <b className={p.verdict}>{VERDICT[p.verdict]}</b>{" "}
                      {p.check}
                      {p.test && (
                        <>
                          {" · "}
                          <code>{p.test}</code>
                        </>
                      )}
                      {p.note && <span className="muted"> · {p.note}</span>}
                    </>
                  ) : (
                    <>
                      {p.check}
                      {p.why && <span className="muted"> · {p.why}</span>}
                    </>
                  )}
                </li>
              ))}
          </ol>
        </section>
      ))}
      {result.kind === "test_check" && result.failures.length > 0 && (
        <>
          <h4>Fails too</h4>
          <ul>
            {result.failures.map((f, i) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: an agent may say the same twice
              <li key={i}>{f}</li>
            ))}
          </ul>
        </>
      )}
      {result.kind === "test_plan" && <Untestable text={result.text} />}
    </>
  );
}

function Untestable({ text }: { text: string }) {
  return (
    text.trim() && (
      <>
        <h4>What unit tests cannot check</h4>
        <p>{text}</p>
      </>
    )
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
  const results = run.scheme.steps.map(({ id }) => run.steps[id]);
  const plan = results.find((s) => s?.result?.kind === "test_plan")?.result;
  const checked = results.find((s) => s?.result?.kind === "test_check");
  if (view.research) return <ForJira research={view.research} />;
  return (
    <>
      <Reviewed run={run} />
      <Commanded run={run} />
      {repos.length > 0 && <Done repos={repos} />}
      {checked?.accepted && (
        <p className="pl-warn">You accepted what the check found as it is.</p>
      )}
      {checked?.result?.kind === "test_check" && (
        <Points result={checked.result} />
      )}
      {plan?.kind === "test_plan" && <Untestable text={plan.text} />}
      <OnStand run={run} view={view} />
      {view.solution_html !== null && (
        <>
          <h4>The solution</h4>
          <JiraHtml html={view.solution_html} />
        </>
      )}
    </>
  );
}
