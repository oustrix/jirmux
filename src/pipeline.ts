import type {
  ActiveChat,
  ChatState,
  Decision,
  Hold,
  Issue,
  Now,
  Pick,
  PipelineSummary,
  PipeStep,
  Place,
  PlaceCard,
  PlaceChoice,
  PlaceTree,
  Run,
  StepNow,
  StepRun,
  WantedRepo,
} from "./api";
import { chatLabel } from "./chats";
import { plural } from "./plural";
import { hhmm, shortDate } from "./time";

// ---- outside the task ----

/** What a card says about a task's pipeline. */
export const pipelineLine = (p: PipelineSummary) =>
  p.state === "needs_you" ? `needs you: ${p.label}` : p.label;

/** What a task is doing, in one line. */
export interface TaskLine {
  issue: Issue;
  state: ChatState;
  line: string;
}

const chatLine = ({ issue, state, asks }: ActiveChat): TaskLine => ({
  issue,
  state,
  line: chatLabel(state, asks),
});

/** A chat calls the user and the pipeline does not, or the pipeline stands: then
 * any active chat has more to tell. */
const chatFirst = (chat: ActiveChat, state?: ChatState) =>
  state === "not_running" ||
  (chat.state === "needs_you" && state !== "needs_you");

/** A task tells about its pipeline, unless a chat of it comes first. `chat`: its
 * most urgent one. */
export function taskLine(
  chat?: ActiveChat,
  pipeline?: PipelineSummary,
): TaskLine | undefined {
  if (!pipeline) return chat && chatLine(chat);
  const state = callingState(pipeline);
  if (chat && chatFirst(chat, state)) return chatLine(chat);
  return { issue: pipeline.issue, state, line: callingLine(pipeline) };
}

/** One that holds no work calls nobody, whatever it asks. */
export const callingState = (p: PipelineSummary): ChatState =>
  p.state === "needs_you" && !p.calls ? "not_running" : p.state;

/** `pipelineLine`, but one that calls nobody does not say that it needs them. */
export const callingLine = (p: PipelineSummary) =>
  callingState(p) === p.state ? pipelineLine(p) : factoryLine(p);

/** `taskLine` for the task's card, in the words of the factory. */
export function cardLine(
  chat?: ActiveChat,
  pipeline?: PipelineSummary,
): TaskLine | undefined {
  if (!pipeline) return chat && chatLine(chat);
  const { issue, shown } = pipeline;
  const state = callingState(pipeline);
  // What it asks is told by it, not by its agent's chat.
  const asks = state !== pipeline.state;
  const first =
    chat &&
    (asks
      ? !chat.agent && chat.state === "needs_you"
      : !shown || chatFirst(chat, state));
  return first ? chatLine(chat) : { issue, state, line: factoryLine(pipeline) };
}

/** What the card of a task says about its pipeline. */
export function factoryLine(p: PipelineSummary): string {
  if (p.state === "finished")
    return p.research ? "Analytics is ready" : "Ready for a pull request";
  if (p.factory) return `Factory · ${factoryWork(p)}`;
  if (p.calls || !p.asks) return pipelineLine(p);
  // The step that waits for the approval has no agent.
  return p.agent === null && !p.other_kind ? solutionLine(p) : p.asks;
}

function factoryWork({ asks, label, agent, state }: PipelineSummary): string {
  if (asks) return asks;
  const step = label.replace(/^factory: /, "");
  if (agent === null || (state !== "working" && step === label)) return step;
  if (state !== "working") return `${agent} waits`;
  return step === label ? `${agent} is ${label}` : agent;
}

function solutionLine({ decisions, research }: PipelineSummary): string {
  if (research) return "Research ready";
  if (!decisions?.all) return "Solution ready";
  const { all, yours } = decisions;
  const left =
    yours === 0 ? "all clear" : `${yours} ${yours === 1 ? "is" : "are"} yours`;
  return `Solution ready · ${plural(all, "decision")}, ${left}`;
}

// ---- the diagram ----

/** The upper left corner of a step. */
export type Pos = [number, number];
export const NODE = { width: 112, height: 50 };

/** From the right side of one step to the left side of another. */
export function edgePath(from: Pos, to: Pos): string {
  const [x1, y1] = [from[0] + NODE.width, from[1] + NODE.height / 2];
  // The tip of the arrow stays off the border.
  const [x2, y2] = [to[0] - 2, to[1] + NODE.height / 2];
  const bend = Math.max(8, (x2 - x1) / 2);
  return `M${x1} ${y1}C${x1 + bend} ${y1},${x2 - bend} ${y2},${x2} ${y2}`;
}

/** Between two steps that stand one above the other: from the nearer sides. */
export function besidePath(from: Pos, to: Pos): string {
  const down = to[1] >= from[1];
  const middle = NODE.width / 2;
  const [y1, y2] = down
    ? [from[1] + NODE.height, to[1] - 2]
    : [from[1], to[1] + NODE.height + 2];
  return `M${from[0] + middle} ${y1}L${to[0] + middle} ${y2}`;
}

/** The corner everything is drawn from: a position written by hand may be
 * negative. */
export const origin = (steps: PipeStep[]): Pos => [
  Math.min(0, ...steps.map((s) => s.pos[0])),
  Math.min(0, ...steps.map((s) => s.pos[1])),
];

export function bounds(steps: PipeStep[]): { width: number; height: number } {
  if (steps.length === 0) return { width: 0, height: 0 };
  const [left, top] = origin(steps);
  return {
    width: Math.max(...steps.map((s) => s.pos[0])) + NODE.width - left,
    height: Math.max(...steps.map((s) => s.pos[1])) + NODE.height - top,
  };
}

// ---- what a run does; times are Unix seconds ----

/** "45s", "12m", "1h09m" */
export function spent(seconds: number): string {
  if (seconds < 60) return `${Math.floor(seconds)}s`;
  const min = Math.floor(seconds / 60);
  if (min < 60) return `${min}m`;
  return `${Math.floor(min / 60)}h${String(min % 60).padStart(2, "0")}m`;
}

/** "14:02", with the date when it is not today. */
export function moment(at: number, now: number): string {
  const [then, today] = [new Date(at * 1000), new Date(now * 1000)];
  const time = hhmm(then);
  return then.toDateString() === today.toDateString()
    ? time
    : `${shortDate(then.toISOString())}, ${time}`;
}

/** With the turn that runs. */
export const workedFor = (s: StepRun, live: StepNow, now: number) =>
  s.worked +
  (live.turn_since === null ? 0 : Math.max(0, now - live.turn_since));

/** The state in words. */
export function stateOf(s: StepRun, live: StepNow): string {
  switch (s.state) {
    case "waiting":
      return "waiting";
    case "working":
      return live.silent ? "silent" : "working";
    case "needs_you":
      return "needs you";
    case "interrupted":
      return s.why?.kind === "limit" ? "usage limit" : "interrupted";
    case "found":
      return "waits for the other checks";
    case "done":
      return "done";
  }
}

/** The line of a step in the diagram. */
export function stepLine(s: StepRun, live: StepNow, now: number): string {
  if (s.state === "waiting") return "waiting";
  const time = workedFor(s, live, now);
  const timed = s.state === "working" || s.state === "done";
  return `${s.state === "done" ? "✓" : "●"} ${stateOf(s, live)}${
    timed && time > 0 ? ` · ${spent(time)}` : ""
  }`;
}

export function total(
  run: Run,
  live: Now["steps"],
  now: number,
): { seconds: number; tokens: number } {
  const steps = Object.entries(run.steps);
  return {
    seconds: steps.reduce(
      (sum, [id, s]) => sum + workedFor(s, live[id], now),
      0,
    ),
    tokens: steps.reduce((sum, [, s]) => sum + s.tokens, 0),
  };
}

/** The step that proposes the solution. */
export const solutionStep = (run: Run) =>
  run.scheme.steps.find((s) => s.kind === "agent" && s.result === "solution");

/** The step whose agent researches the task, in one that ends in analytics. */
export const researchStep = (run: Run) =>
  run.scheme.steps.find((s) => s.kind === "agent" && s.result === "research");

export const reviewStep = (run: Run) =>
  run.scheme.steps.find((s) => s.kind === "revmux");

export const standPlanStep = (run: Run) =>
  run.scheme.steps.find((s) => s.kind === "agent" && s.result === "stand_plan");

export const standCheckStep = (run: Run) =>
  run.scheme.steps.find(
    (s) => s.kind === "agent" && s.result === "stand_check",
  );

function roleName(run: Run, step: PipeStep | undefined): string {
  if (step?.kind !== "agent") return "";
  return run.agents.find((a) => a.id === step.agent)?.name ?? step.agent;
}

/** Whose work the step is, with the repository when it is one part of a task:
 * several may be at work at once. */
export function agentName(run: Run, step: PipeStep | undefined): string {
  const name = roleName(run, step);
  const part = step?.kind === "agent" && !!step.repos?.length;
  return part ? `${name} (${step.name})` : name;
}

/** The agents that start once the solution is approved. */
export function startsNext(run: Run): string[] {
  const approval = run.scheme.steps.find((s) => s.kind === "approval")?.id;
  const next = run.scheme.steps.filter(
    (s) => approval !== undefined && s.after.includes(approval),
  );
  const names = new Set(next.map((s) => roleName(run, s)));
  return [...names].filter((name) => name !== "");
}

// ---- the decisions of a solution ----

/** Why it is for the user; empty when it is not. */
export const whyYours = (d: Decision): string =>
  [
    d.reversible ? "" : "cannot be undone",
    d.in_scope ? "" : "outside the task",
    d.recommended === null ? "no recommendation" : "",
  ]
    .filter(Boolean)
    .join(", ");

export const isClear = (d: Decision) => whyYours(d) === "";

/** The user's pick, or else what is recommended. */
export const pickedOption = (d: Decision, picks: Pick[]): number | null =>
  picks.find((p) => p.decision === d.id)?.option ?? d.recommended;

/** The option of every decision; whose choice it is, the backend tells. */
export function pickOptions(
  decisions: Decision[],
  picks: Pick[],
): { picks: Pick[] } | { problem: string } {
  const sent: Pick[] = [];
  for (const d of decisions) {
    const option = pickedOption(d, picks);
    if (option === null) return { problem: `Choose an option: ${d.question}` };
    sent.push({ decision: d.id, option });
  }
  return { picks: sent };
}

/** What is sent back, with the options the user has chosen: the Architect would
 * not know of them, nor would the next card. */
export function withPicks(
  text: string,
  decisions: Decision[],
  picks: Pick[],
): string {
  const lines = decisions.flatMap((d) => {
    const pick = picks.find((p) => p.decision === d.id);
    return pick ? [`- ${d.question}: ${d.options[pick.option - 1]}`] : [];
  });
  if (lines.length === 0) return text;
  return `${text}\n\nOptions I have chosen:\n${lines.join("\n")}`;
}

/** Why jirmux did not accept the solution by itself, where its decisions do not
 * tell it. */
export function holdLine(hold: Hold): string | null {
  switch (hold.kind) {
    case "decisions":
      return null;
    case "questions":
      return "the solution has open questions";
    case "stored_data":
      return `it seems to change stored data: ${hold.words.map((w) => `“${w}”`).join(", ")}`;
    case "not_listed":
      return "the solution does not list its decisions";
    case "task_changed":
      return "the task has changed or was analysed again: check that the solution fits it, and analyse it again if the analysis is outdated";
    case "discussed":
      return "the Architect's chat went on after the solution, and no other has come since";
    case "repos":
      return `the analysis did not pick ${joined(hold.names)}`;
    case "worktree":
      return hold.repo === null
        ? hold.message
        : `${hold.repo}: ${hold.message}`;
  }
}

// ---- the worktrees of an approval ----

/** Those of the cards that are about `wanted`, with the reasons given there. A
 * repository has none when the run has its worktree; any other one without a
 * card must not be approved unseen. */
export const cardsFor = (
  cards: PlaceCard[],
  wanted: WantedRepo[],
  places: Place[],
): PlaceCard[] =>
  wanted.flatMap(({ name, why }): PlaceCard[] => {
    const card = cards.find((c) => c.repo === name);
    if (card) return [{ ...card, why }];
    if (places.some((p) => p.repo === name)) return [];
    const message = `${name}: its worktree is not known`;
    return [{ repo: name, why, state: { kind: "problem", message } }];
  });

/** Those of `wanted` without a card, as the run has their worktrees. */
export const keptOf = (
  cards: PlaceCard[],
  wanted: WantedRepo[],
  places: Place[],
): WantedRepo[] =>
  wanted.filter(
    ({ name }) =>
      !cards.some((c) => c.repo === name) &&
      places.some((p) => p.repo === name),
  );

/** What the user chose: a branch by `base/<repo>`, a worktree by
 * `dir/<repo>`. */
export type Picks = Record<string, string>;

/** The worktree that is meant: the only one, or the one chosen. */
export const pickedTree = (
  repo: string,
  trees: PlaceTree[],
  picks: Picks,
): PlaceTree | undefined =>
  trees.length === 1
    ? trees[0]
    : trees.find((t) => t.dir === picks[`dir/${repo}`]);

/** The branch to start from; `undefined` when it has to be chosen. */
export function pickedBase(
  repo: string,
  plan: { base: string | null; local_branches: string[] },
  picks: Picks,
): string | undefined {
  const base = picks[`base/${repo}`] ?? plan.base;
  return plan.local_branches.find((b) => b === base);
}

/** What to send for a repository, or why it cannot be approved. */
export function choose(
  { repo, state }: PlaceCard,
  picks: Picks,
): { choice: PlaceChoice } | { problem: string } {
  const none = { repo, plan: null, base: null, dir: null, branch: null };
  if (state.kind === "problem") return { problem: state.message };
  if (state.kind === "there") {
    const tree = pickedTree(repo, state.trees, picks);
    if (!tree) return { problem: `Choose a worktree of ${repo}` };
    if (tree.branch === "detached")
      return {
        problem: `${repo} is on no branch: check one out in ${tree.path} first`,
      };
    if (tree.uncommitted > 0)
      return {
        problem: `${repo} has ${plural(tree.uncommitted, "uncommitted file")}: commit them or put them away`,
      };
    return { choice: { ...none, dir: tree.dir, branch: tree.branch } };
  }
  const { plan } = state;
  if (plan.kind !== "AddNewBranch") return { choice: { ...none, plan } };
  const base = pickedBase(repo, plan, picks);
  if (base === undefined)
    return { problem: `Choose the branch to start from in ${repo}` };
  return {
    choice: { ...none, plan, base: base === plan.base ? null : base },
  };
}

/** "a, b and c" */
export const joined = (names: string[]) =>
  names.length < 2
    ? names.join("")
    : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;

/** What an approval does to the worktrees: "Creates worktrees in a and b". */
export function placesLine(cards: PlaceCard[]): string {
  const of = (kind: "new" | "there") =>
    cards.filter((c) => c.state.kind === kind).map((c) => c.repo);
  const [made, used] = [of("new"), of("there")];
  const parts = [];
  if (made.length > 0)
    parts.push(
      `creates ${made.length > 1 ? "worktrees" : "a worktree"} in ${joined(made)}`,
    );
  if (used.length > 0)
    parts.push(
      `works in the ${used.length > 1 ? "worktrees" : "worktree"} of ${joined(used)}`,
    );
  const line = parts.join(", ") || "no new worktrees";
  return line[0].toUpperCase() + line.slice(1);
}
