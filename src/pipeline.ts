import type {
  ActiveChat,
  ChatState,
  Issue,
  PipelineSummary,
  PipeStep,
  Place,
  PlaceCard,
  PlaceChoice,
  PlaceTree,
  Run,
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

/** A task tells about its pipeline, unless a chat of it calls the user and the
 * pipeline does not, or the pipeline stands: then any active chat has more to
 * tell. `chat`: its most urgent one. */
export function taskLine(
  chat?: ActiveChat,
  pipeline?: PipelineSummary,
): TaskLine | undefined {
  const chatFirst =
    chat &&
    (pipeline?.state === "not_running" ||
      (chat.state === "needs_you" && pipeline?.state !== "needs_you"));
  if (pipeline && !chatFirst) {
    const { issue, state } = pipeline;
    return { issue, state, line: pipelineLine(pipeline) };
  }
  if (!chat) return undefined;
  const { issue, state, asks } = chat;
  return { issue, state, line: chatLabel(state, asks) };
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
export const workedFor = (s: StepRun, now: number) =>
  s.worked + (s.turn_since === null ? 0 : Math.max(0, now - s.turn_since));

/** The state in words. */
export function stateOf(s: StepRun): string {
  switch (s.state) {
    case "waiting":
      return "waiting";
    case "working":
      return s.silent ? "silent" : "working";
    case "needs_you":
      return "needs you";
    case "interrupted":
      return s.why?.kind === "limit" ? "usage limit" : "interrupted";
    case "done":
      return "done";
  }
}

/** The line of a step in the diagram. */
export function stepLine(s: StepRun, now: number): string {
  if (s.state === "waiting") return "waiting";
  const time = workedFor(s, now);
  const timed = s.state === "working" || s.state === "done";
  return `${s.state === "done" ? "✓" : "●"} ${stateOf(s)}${
    timed && time > 0 ? ` · ${spent(time)}` : ""
  }`;
}

/** Without `now` the turns that run do not count. */
export function total(run: Run, now = 0): { seconds: number; tokens: number } {
  const steps = Object.values(run.steps);
  return {
    seconds: steps.reduce((sum, s) => sum + workedFor(s, now), 0),
    tokens: steps.reduce((sum, s) => sum + s.tokens, 0),
  };
}

/** The step that proposes the solution. */
export const solutionStep = (run: Run) =>
  run.scheme.steps.find((s) => s.kind === "agent" && s.result === "solution");

const isReady = (run: Run) =>
  run.scheme.steps.some(
    (s) => s.kind === "ready" && run.steps[s.id]?.state === "done",
  );

const isDone = (run: Run) => run.issue.status_category === "done";

/** What the user stopped or a limit holds does not call them. */
const needsYou = (run: Run, s: StepRun | undefined) =>
  s?.state === "needs_you" ||
  (s?.state === "interrupted" && s.why?.kind === "restarted" && !run.paused);

/** The step to show until the user chooses one. */
export function defaultStep(run: Run): string {
  const { steps } = run.scheme;
  const first = (fits: (s: StepRun) => boolean) =>
    steps.find((s) => run.steps[s.id] && fits(run.steps[s.id]))?.id;
  return (
    first((s) => needsYou(run, s)) ??
    (run.offered ? solutionStep(run)?.id : undefined) ??
    first((s) => s.state === "working") ??
    (isReady(run) ? steps.find((s) => s.kind === "ready")?.id : undefined) ??
    first((s) => s.state === "interrupted") ??
    first((s) => s.state === "waiting") ??
    steps[0]?.id ??
    ""
  );
}

export type Standing =
  "needs_you" | "working" | "ready" | "paused" | "interrupted" | "waiting";

export function standing(run: Run): Standing {
  const all = Object.values(run.steps);
  const some = (state: StepRun["state"]) => all.some((s) => s.state === state);
  // What a paused pipeline of a done task asks for, nobody needs any more.
  const over = run.paused && isDone(run);
  if (!over && (run.offered || all.some((s) => needsYou(run, s))))
    return "needs_you";
  if (some("working")) return "working";
  if (isReady(run)) return "ready";
  if (run.paused) return "paused";
  return some("interrupted") ? "interrupted" : "waiting";
}

/** The buttons that would change something. */
export function controls(run: Run) {
  const all = Object.values(run.steps);
  const working = all.some((s) => s.state === "working");
  const over = isReady(run) && !working;
  // After a limit it goes on by itself.
  const stands = all.some(
    (s) => s.state === "interrupted" && s.why?.kind !== "limit",
  );
  return {
    pause: !run.paused && !over,
    goOn: (run.paused && !over) || stands,
    stop: working,
  };
}

/** Whether everything before the step is done. */
export function ledTo(run: Run, id: string): boolean {
  const after = run.scheme.steps.find((s) => s.id === id)?.after ?? [];
  return after.every((a) => run.steps[a]?.state === "done" && ledTo(run, a));
}

const pastApproval = (run: Run, id: string): boolean => {
  const { steps } = run.scheme;
  const after = steps.find((s) => s.id === id)?.after ?? [];
  return after.some(
    (a) =>
      steps.find((s) => s.id === a)?.kind === "approval" ||
      pastApproval(run, a),
  );
};

/** Nobody needs the solution of a task that is done. */
export const heldAsDone = (run: Run, id: string) =>
  isDone(run) && !pastApproval(run, id);

export function agentName(run: Run, step: PipeStep | undefined): string {
  if (step?.kind !== "agent") return "";
  return run.agents.find((a) => a.id === step.agent)?.name ?? step.agent;
}

/** The agents that start once the solution is approved. */
export function startsNext(run: Run): string[] {
  const approval = run.scheme.steps.find((s) => s.kind === "approval")?.id;
  const next = run.scheme.steps.filter(
    (s) => approval !== undefined && s.after.includes(approval),
  );
  return next.map((s) => agentName(run, s)).filter((name) => name !== "");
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
