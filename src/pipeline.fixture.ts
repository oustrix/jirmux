import type {
  Agent,
  Decision,
  Finding,
  Issue,
  Now,
  PipelineView,
  PipeStep,
  PlaceCard,
  Report,
  Run,
  Solution,
  StepNow,
  StepRun,
} from "./api";

export const ISSUE: Issue = {
  key: "K-1",
  summary: "Do it",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Bug",
  kind: "bug",
  priority: "High",
  updated: "",
  sprints: [],
};

const agent = (id: string, name: string, access: Agent["access"]): Agent => ({
  id,
  name,
  prompt: "",
  model: { model: null, effort: null },
  access,
  skills: [],
  commands: [],
  mcp: [],
});

const STEPS: PipeStep[] = [
  {
    id: "analysis",
    name: "Analysis",
    after: [],
    pos: [0, 0],
    kind: "analysis",
  },
  {
    id: "solution",
    name: "Solution",
    after: ["analysis"],
    pos: [128, 0],
    kind: "agent",
    agent: "architect",
    task: "",
    access: null,
    result: "solution",
  },
  {
    id: "approval",
    name: "Approval",
    after: ["solution"],
    pos: [256, 0],
    kind: "approval",
  },
  {
    id: "code",
    name: "Code",
    after: ["approval"],
    pos: [384, 0],
    kind: "agent",
    agent: "implementer",
    task: "",
    access: null,
    result: "code",
  },
  { id: "ready", name: "Ready", after: ["code"], pos: [512, 0], kind: "ready" },
];

export const stepRun = (over: Partial<StepRun> = {}): StepRun => ({
  state: "waiting",
  why: null,
  chat: null,
  started_at: null,
  finished_at: null,
  worked: 0,
  tokens: 0,
  result: null,
  accepted: false,
  skipped: false,
  ...over,
});

const DONE = stepRun({ state: "done", finished_at: 1000 });

export const solution = (...names: string[]): Solution => ({
  text: "The plan",
  repos: names.map((name) => ({ name, why: `why ${name}` })),
  questions: [],
  decisions: [],
  parts: [],
});

/** Approved in parts, `web` after `api`, which is at work. */
export const partsRun = (): Run => {
  const run = codeRun();
  const part = (repo: string, after: string[], x: number): PipeStep => {
    const code = STEPS[3];
    if (code.kind !== "agent") throw new Error("not the code");
    return {
      ...code,
      id: `code/${repo}`,
      name: repo,
      after: ["approval", ...after],
      pos: [x, 0],
      repos: [repo],
    };
  };
  const [ready] = STEPS.slice(-1);
  const { code: _, ...others } = run.steps;
  return {
    ...run,
    scheme: {
      steps: [
        ...STEPS.slice(0, 3),
        part("api", [], 384),
        part("web", ["code/api"], 512),
        { ...ready, after: ["code/web"], pos: [640, 0] },
      ],
    },
    steps: {
      ...others,
      "code/api": stepRun({ state: "working", chat: "a" }),
      "code/web": stepRun(),
    },
  };
};

/** Clear, unless `over` says otherwise; its options are "a<id>" and "b<id>". */
export const decision = (
  id: number,
  over: Partial<Decision> = {},
): Decision => ({
  id,
  question: `Question ${id}?`,
  options: [`a${id}`, `b${id}`],
  recommended: 1,
  reversible: true,
  in_scope: true,
  why: "",
  ...over,
});

/** Analysed, the solution proposed by the chat `arch`, waiting for the user;
 * `steps` changes that. */
export const pipeRun = (
  steps: Record<string, Partial<StepRun>> = {},
  over: Partial<Run> = {},
): Run => {
  const all: Record<string, StepRun> = {
    analysis: DONE,
    solution: {
      ...DONE,
      chat: "arch",
      worked: 240,
      tokens: 310_000,
      result: { kind: "solution", ...solution("api", "web") },
    },
    approval: stepRun({ state: "needs_you", why: { kind: "approval" } }),
    code: stepRun(),
    ready: stepRun(),
  };
  for (const [id, s] of Object.entries(steps)) all[id] = { ...all[id], ...s };
  return {
    issue: ISSUE,
    scheme: { steps: STEPS },
    agents: [
      agent("architect", "Architect", "read"),
      agent("implementer", "Implementer", "edit"),
    ],
    analysis_at: 0,
    started_at: 0,
    paused: false,
    steps: all,
    solution_version: 3,
    approved: null,
    offered: null,
    places: [],
    task_changed: false,
    book: { findings: [], last_id: 0, tokens: 0 },
    fixing: { rounds: 0, hold: null },
    seen: false,
    factory: { at: 1, analysis_at: 1, fixes: true, hold: null },
    choices: [],
    left_board: false,
    filed: false,
    ...over,
  };
};

const point = { known: "", options: [], recommended: "", agreed: "" };
const RESEARCH_POINTS = [
  { ...point, id: 2, question: "New API?", agreed: "No" },
  {
    id: 3,
    question: "Per project?",
    known: "Rows of `quota` are per resource",
    options: ["Resource", "Project"],
    recommended: "Resource",
    agreed: "",
  },
];

/** Of an analytics task: the research of the chat `ana` waits for the user, with
 * the point 2 settled. */
export const researchRun = (
  steps: Record<string, Partial<StepRun>> = {},
  over: Partial<Run> = {},
): Run => {
  const run = pipeRun({}, over);
  const [analysis, solution, approval] = run.scheme.steps;
  const { analysis: done, approval: asks } = run.steps;
  const all: Record<string, StepRun> = {
    analysis: done,
    research: {
      ...DONE,
      chat: "ana",
      result: {
        kind: "research",
        text: "Now",
        points: RESEARCH_POINTS,
        summary: "S",
      },
    },
    approval: asks,
    ready: stepRun(),
  };
  for (const [id, s] of Object.entries(steps)) all[id] = { ...all[id], ...s };
  return {
    ...run,
    issue: { ...ISSUE, kind: "analytics" },
    scheme: {
      steps: [
        analysis,
        {
          ...solution,
          id: "research",
          name: "Research",
          agent: "analyst",
          result: "research",
        } as PipeStep,
        { ...approval, after: ["research"] },
        {
          id: "ready",
          name: "Ready",
          after: ["approval"],
          pos: [384, 0],
          kind: "ready",
        },
      ],
    },
    agents: [agent("analyst", "Analyst", "read")],
    steps: all,
    ...over,
  };
};

export const RESEARCH_VIEW = {
  points: RESEARCH_POINTS,
  text_html: "<p>How it is</p>",
  summary_html: "<h2>For all</h2>",
  summary_wiki: "h2. For all",
};

/** Approved, with the chat `impl` at work. */
export const codeRun = (
  code: Partial<StepRun> = {},
  over: Partial<Run> = {},
  ready: Partial<StepRun> = {},
): Run =>
  pipeRun(
    {
      approval: DONE,
      code: { state: "working", chat: "impl", ...code },
      ready,
    },
    {
      approved: solution("api", "web"),
      places: [{ repo: "api", path: "/wt/K-1/api", start: "abc" }],
      ...over,
    },
  );

/** With Unit QA: the check of its two points stands as `check` says. */
export const testedRun = (check: Partial<StepRun> = {}): Run => {
  const run = codeRun({ ...DONE, chat: "impl" });
  const qa = {
    kind: "agent",
    agent: "unit-qa",
    task: "",
    access: null,
  } as const;
  const [ready] = run.scheme.steps.slice(-1);
  const steps: PipeStep[] = [
    ...run.scheme.steps
      .slice(0, -1)
      .map((s) =>
        s.kind === "agent" && s.id === "code"
          ? { ...s, receives: ["test-plan"] }
          : s,
      ),
    {
      ...qa,
      id: "test-plan",
      name: "Test plan",
      after: ["approval"],
      pos: [384, 80],
      result: "test_plan",
    },
    {
      ...qa,
      id: "test-check",
      name: "Check the tests",
      after: ["test-plan", "code"],
      pos: [512, 0],
      result: "test_check",
    },
    { ...ready, after: ["test-check"], pos: [640, 0] },
  ];
  return {
    ...run,
    scheme: { steps },
    agents: [...run.agents, agent("unit-qa", "Unit QA", "commands")],
    steps: {
      ...run.steps,
      "test-plan": {
        ...DONE,
        result: {
          kind: "test_plan",
          points: [
            { id: 1, repo: "api", check: "Empty is refused", why: "a key" },
            { id: 2, repo: "web", check: "Old names stay", why: "" },
          ],
          text: "The look of the form",
        },
      },
      "test-check": stepRun({
        state: "needs_you",
        why: { kind: "tests" },
        chat: "qa",
        result: {
          kind: "test_check",
          points: [
            {
              id: 1,
              verdict: "passed",
              test: "TestEmpty",
              note: "",
              repo: "api",
              check: "Empty is refused",
            },
            {
              id: 2,
              verdict: "missing",
              test: "",
              note: "Only new ones",
              repo: "web",
              check: "Old names stay",
            },
          ],
          failures: ["TestOld"],
        },
        ...check,
      }),
    },
  };
};

export const finding = (id: number, over: Partial<Finding> = {}): Finding => ({
  id,
  repo: "api",
  file: "src/key.go",
  line: 10 * id,
  end_line: 10 * id,
  severity: "major",
  title: `Title ${id}`,
  body: `Body ${id}`,
  fix: "",
  checked: true,
  stand: { kind: "open" },
  must_fix: false,
  ...over,
});

/** The tests are good, and the review of two repositories stands as `review`
 * says. */
export const reviewedRun = (
  review: Partial<StepRun> = {},
  findings: Finding[] = [],
  over: Partial<Run> = {},
): Run => {
  const run = testedRun({ ...DONE, chat: "qa" });
  const steps = run.scheme.steps.map((s) =>
    s.kind === "ready" ? { ...s, after: ["test-check", "review"] } : s,
  );
  const report = (repo: string, to: string): Report => ({
    repo,
    from: "abc",
    to,
    findings: [],
    notes: [],
    questions: [],
    tokens: 1000,
  });
  return {
    ...run,
    scheme: {
      steps: [
        ...steps.slice(0, -1),
        {
          id: "review",
          name: "Review",
          after: ["code"],
          pos: [512, 80],
          kind: "revmux",
        },
        ...steps.slice(-1),
      ],
    },
    book: { findings, last_id: findings.length, tokens: 2_000_000 },
    steps: {
      ...run.steps,
      review: stepRun({
        state: "needs_you",
        why: { kind: "findings" },
        result: {
          kind: "review",
          reports: [
            report("api", "1234567890abcdef"),
            report("web", "fedcba0987654321"),
          ],
        },
        ...review,
      }),
    },
    ...over,
  };
};

/** With Manual QA: the check of its two points stands as `check` says. */
export const standRun = (
  check: Partial<StepRun> = {},
  findings: Finding[] = [],
  plan: Partial<StepRun> = {},
): Run => {
  const run = codeRun({ ...DONE, chat: "impl" });
  const qa = {
    kind: "agent",
    agent: "manual-qa",
    task: "",
    access: null,
  } as const;
  const [ready] = run.scheme.steps.slice(-1);
  const point = { steps: ["Send it"], why: "" };
  const place = { repo: "", file: "", line: 0, was: "" };
  const steps: PipeStep[] = [
    ...run.scheme.steps.slice(0, -1),
    {
      ...qa,
      id: "stand-plan",
      name: "Stand plan",
      after: ["approval"],
      pos: [384, 80],
      result: "stand_plan",
    },
    {
      ...qa,
      id: "stand-check",
      name: "Check the stand plan",
      after: ["stand-plan", "code"],
      pos: [512, 0],
      result: "stand_check",
    },
    { ...ready, after: ["stand-check"], pos: [640, 0] },
  ];
  return {
    ...run,
    scheme: { steps },
    agents: [...run.agents, agent("manual-qa", "Manual QA", "read")],
    book: { findings, last_id: findings.length, tokens: 0 },
    steps: {
      ...run.steps,
      "stand-plan": { ...DONE, chat: "plan", ...plan },
      "stand-check": stepRun({
        state: "needs_you",
        why: { kind: "stand" },
        chat: "mqa",
        result: {
          kind: "stand_check",
          points: [
            {
              ...point,
              ...place,
              id: 1,
              check: "Empty is refused",
              expected: "422",
              verdict: "changed",
              note: "As the other handlers",
              was: "400",
            },
            {
              ...point,
              ...place,
              id: 2,
              check: "Old keys stay",
              expected: "All",
              verdict: "differs",
              note: "Some are left out",
              repo: "api",
              file: "a.go",
            },
          ],
          prepare: "",
          unknown: [],
        },
        ...check,
      }),
    },
  };
};

export const newPlace = (
  repo: string,
  base: string | null = "master",
): PlaceCard => ({
  repo,
  why: `why ${repo}`,
  state: {
    kind: "new",
    plan: {
      kind: "AddNewBranch",
      path: `/wt/K-1/${repo}`,
      branch: "K-1",
      base,
      local_branches: ["master", "release"],
    },
  },
});

export const placeThere = (
  repo: string,
  ...trees: { dir: string; branch?: string; uncommitted?: number }[]
): PlaceCard => ({
  repo,
  why: `why ${repo}`,
  state: {
    kind: "there",
    trees: trees.map((t) => ({
      path: `/wt/K-1/${t.dir}`,
      branch: "K-1",
      uncommitted: 0,
      ...t,
    })),
  },
});

export const stepNow = (over: Partial<StepNow> = {}): StepNow => ({
  turn_since: null,
  silent: false,
  needs_you: false,
  waits_for: null,
  findings_to: null,
  can_settle: false,
  can_loop: false,
  can_skip: false,
  stage: null,
  ...over,
});

/** What the backend tells of a run whose first step at hand works, or else
 * waits for the user; anything else a test tells itself. */
export const nowOf = (run: Run): Now => {
  const { steps } = run.scheme;
  const is = (...states: StepRun["state"][]) =>
    steps.find((s) => states.includes(run.steps[s.id].state))?.id;
  const calls =
    is("needs_you", "interrupted") ?? (run.offered ? "solution" : undefined);
  const works = is("working");
  return {
    standing: calls ? "needs_you" : works ? "working" : "waiting",
    step: calls ?? works ?? is("waiting") ?? "ready",
    can_pause: true,
    can_continue: false,
    can_stop: works !== undefined,
    steps: Object.fromEntries(steps.map((s) => [s.id, stepNow()])),
    max_rounds: 3,
  };
};

export const pipeView = (
  run: Run | null,
  {
    now,
    ...over
  }: Partial<Omit<PipelineView, "now">> & { now?: Partial<Now> } = {},
): PipelineView => ({
  run,
  now: run && {
    ...nowOf(run),
    ...now,
    steps: { ...nowOf(run).steps, ...now?.steps },
  },
  solution_html: run && "<p>The plan</p>",
  offered_html: run?.offered ? "<p>A better plan</p>" : null,
  text_html: {},
  stand: {},
  carried: null,
  research: null,
  other_kind: false,
  hold: run?.factory?.hold ?? null,
  cards: [],
  moved: [],
  error: null,
  can_start: null,
  hand_over:
    run === null ? "rule" : run.approved || run.factory ? null : "approval",
  ...over,
});
