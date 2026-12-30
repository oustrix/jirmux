import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CommandRun, Run, StepNow, StepRun } from "../api";
import {
  ISSUE,
  nowOf,
  pipeView,
  reviewedRun,
  stepNow,
} from "../pipeline.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  retryStep: vi.fn(),
  sendFindings: vi.fn(),
  acceptFindings: vi.fn(),
  skipReview: vi.fn(),
  onPipelineChanged: vi.fn(),
  pipelines: vi.fn(),
  pausePipeline: vi.fn(),
  continuePipeline: vi.fn(),
  stopPipeline: vi.fn(),
  closePipeline: vi.fn(),
  startOver: vi.fn(),
  checkAgain: vi.fn(),
  loopOn: vi.fn(),
}));
vi.mock("../api", () => api);
vi.mock("../dialog", () => ({ confirmClosePipeline: vi.fn() }));

import PipelineTab from "./PipelineTab";

const RUNS: CommandRun[] = [
  {
    repo: "api",
    outcome: { kind: "failed", code: 1 },
    output: "a.go:1 <b>unused</b>",
  },
  { repo: "web", outcome: { kind: "no_file" }, output: "" },
  { repo: "docs", outcome: { kind: "unchanged" }, output: "" },
];

/** The review is done, and the command stands so. */
const linted = (lint: Partial<StepRun>): Run => {
  const run = reviewedRun({ state: "done", why: null });
  const steps = [...run.scheme.steps];
  steps.splice(-1, 0, {
    id: "lint",
    name: "Lint",
    after: ["code"],
    pos: [512, 160],
    kind: "command",
    command: "make lint",
    when_file: "go.mod",
  });
  const s: StepRun = {
    ...run.steps.review,
    state: "needs_you",
    why: { kind: "command" },
    result: { kind: "command", runs: RUNS },
    ...lint,
  };
  return { ...run, scheme: { steps }, steps: { ...run.steps, lint: s } };
};

const show = async (run: Run, live: Partial<StepNow> = {}) => {
  const now = nowOf(run);
  now.steps.lint = stepNow(live);
  api.getPipeline.mockResolvedValue({ ...pipeView(run), now });
  render(
    <PipelineTab
      issue={ISSUE}
      onOpenChat={vi.fn()}
      onOpenAnalysis={vi.fn()}
      onOpenDiff={vi.fn()}
      onOpenPulls={vi.fn()}
    />,
  );
  await act(async () => {});
};
const panel = (name = "Lint") => screen.getByRole("region", { name });
const click = (name: string) =>
  act(
    async () =>
      void fireEvent.click(within(panel()).getByRole("button", { name })),
  );

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.onPipelineChanged.mockResolvedValue(() => {});
});
afterEach(() => {
  cleanup();
  forgetKept();
  vi.resetAllMocks();
});

it("shows what has failed, with its output as text", async () => {
  await show(linted({}), { needs_you: true, findings_to: "Implementer" });
  const text = panel().textContent;
  expect(text).toContain("make lint");
  expect(text).toContain("api: ✕ failed with exit code 1");
  expect(text).toContain("a.go:1 <b>unused</b>");
  expect(text).toContain("web: not run: it has no go.mod");
  expect(text).toContain("docs: not run: no new commits");
  await click("Send to Implementer");
  expect(api.sendFindings).toHaveBeenCalledWith(ISSUE.key, "lint");
  await click("Check again");
  expect(api.retryStep).toHaveBeenCalledWith(ISSUE.key, "lint");
});

it("can be done without when it cannot run", async () => {
  const why = { kind: "failed", message: "api: not found" } as const;
  await show(linted({ why, result: null }), {
    needs_you: true,
    can_skip: true,
  });
  expect(panel().textContent).toContain("api: not found");
  await click("Go on without it");
  expect(api.skipReview).toHaveBeenCalledWith(ISSUE.key, "lint");
});

it("tells where it runs", async () => {
  await show(linted({ state: "working", why: null, result: null }), {
    stage: ["api", null],
  });
  expect(panel().textContent).toContain("The command runs in api.");
});

it("is told of on the ready page", async () => {
  const ready = (lint: Partial<StepRun>) => {
    const run = linted({ state: "done", why: null, ...lint });
    run.steps.ready = { ...run.steps.ready, state: "done" };
    return run;
  };
  await show(ready({ accepted: true }));
  expect(panel("Ready").textContent).toContain(
    "You accepted its failure as it is.",
  );
  cleanup();
  await show(ready({ skipped: true, result: null }));
  expect(panel("Ready").textContent).toContain(
    "No verdict: you let the code go on without it.",
  );
});
