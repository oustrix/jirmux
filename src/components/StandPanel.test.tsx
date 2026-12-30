import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineView, Run, StepNow } from "../api";
import {
  finding,
  ISSUE,
  nowOf,
  pipeView,
  standRun,
  stepNow,
} from "../pipeline.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  retryStep: vi.fn(),
  sendFindings: vi.fn(),
  acceptFindings: vi.fn(),
  skipReview: vi.fn(),
  settleDisputes: vi.fn(),
  onPipelineChanged: vi.fn(),
  pipelines: vi.fn(),
  pausePipeline: vi.fn(),
  continuePipeline: vi.fn(),
  stopPipeline: vi.fn(),
  closePipeline: vi.fn(),
  startOver: vi.fn(),
}));
vi.mock("../api", () => api);
vi.mock("../dialog", () => ({ confirmClosePipeline: vi.fn() }));
const copyRich = vi.hoisted(() => vi.fn());
vi.mock("../clipboard", () => ({ copyRich }));

import PipelineTab from "./PipelineTab";

const go = {
  onOpenChat: vi.fn(),
  onOpenAnalysis: vi.fn(),
  onOpenDiff: vi.fn(),
  onOpenPulls: vi.fn(),
};
const CHECK = "Check the stand plan";
const STAND = {
  "stand-plan": { html: "<p>As planned</p>", wiki: "planned" },
  "stand-check": { html: "<p>As it is</p>", wiki: "exact" },
};
const show = async (
  run: Run,
  live: Partial<StepNow> = {},
  over: Partial<PipelineView> = {},
) => {
  const now = nowOf(run);
  now.steps["stand-check"] = stepNow({ needs_you: true, ...live });
  const view = { ...pipeView(run), now, stand: STAND, ...over };
  api.getPipeline.mockResolvedValue(view);
  render(<PipelineTab issue={ISSUE} {...go} />);
  await act(async () => {});
};
const panel = (name = CHECK) => screen.getByRole("region", { name });
const click = (name: string, of = CHECK) =>
  act(
    async () =>
      void fireEvent.click(within(panel(of)).getByRole("button", { name })),
  );
const DISPUTED = { kind: "disputed", why: "Meant", insists: true } as const;
const DONE = { state: "done", why: null } as const;

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.onPipelineChanged.mockResolvedValue(() => {});
  copyRich.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  forgetKept();
  vi.resetAllMocks();
});

describe("the check of the stand plan", () => {
  it("shows the verdicts, its findings and the plan", async () => {
    await show(standRun({}, [finding(1, { point: 2 }), finding(2)]), {
      findings_to: "Implementer",
    });
    const text = panel().textContent;
    expect(text).toMatch(/changed Empty is refused · As the other handlers/);
    expect(text).toContain("Expected before: 400");
    expect(text).toMatch(/differs from the solution Old keys stay/);
    expect(text).toContain("R1 · Title 1");
    // That one is of the review.
    expect(text).not.toContain("Title 2");
    expect(text).toContain("As it is");
    await click("Send to Implementer");
    expect(api.sendFindings).toHaveBeenCalledWith("K-1", "stand-check");
  });

  it("settles the disputes of both checks where it asks", async () => {
    await show(
      standRun({}, [
        finding(1, { point: 2, stand: DISPUTED }),
        finding(2, { stand: DISPUTED }),
      ]),
      { can_settle: true },
    );
    expect(panel().textContent).toContain("Manual QA insists");
    expect(panel().textContent).toContain("The reviewer insists");
    const boxes = within(panel()).getAllByRole("checkbox");
    expect(boxes).toHaveLength(2);
    fireEvent.click(boxes[1]);
    await click("Have 1 fixed");
    expect(api.settleDisputes).toHaveBeenCalledWith("K-1", [2]);
  });

  it("can be left out when it failed, asks or has lost its chat", async () => {
    for (const why of [
      { kind: "failed", message: "It broke" },
      { kind: "question" },
      { kind: "chat_deleted" },
    ] as const) {
      await show(standRun({ why, result: null }), { can_skip: true });
      await click("Go on without it");
      expect(api.skipReview).toHaveBeenLastCalledWith("K-1", "stand-check");
      cleanup();
    }
    expect(api.skipReview).toHaveBeenCalledTimes(3);
  });
});

describe("a ready run", () => {
  const ready = (run: Run): Run => ({
    ...run,
    steps: { ...run.steps, ready: { ...run.steps.ready, state: "done" } },
  });

  it("has the exact plan to copy", async () => {
    await show(ready(standRun(DONE)));
    const text = panel("Ready").textContent;
    expect(text).toContain("To try on the stand");
    expect(text).toContain("As it is");
    expect(text).not.toContain("As planned");
    await click("Copy", "Ready");
    expect(copyRich).toHaveBeenCalledWith("exact", "<p>As it is</p>");
  });

  it("says that the plan was not compared", async () => {
    const run = standRun({ ...DONE, result: null, skipped: true }, [
      finding(1, { point: 2, stand: { kind: "fixed" } }),
    ]);
    const { "stand-check": _, ...stand } = STAND;
    await show(ready(run), {}, { stand });
    const text = panel("Ready").textContent;
    expect(text).toContain("Not compared with the code");
    expect(text).toContain("As planned");
    expect(text).toMatch(/Found before in api.*Title 1/);
  });

  it("says that there is no plan", async () => {
    const run = standRun({ ...DONE, result: null }, [], { skipped: true });
    await show(ready(run), {}, { stand: {} });
    expect(panel("Ready").textContent).toContain("No plan: you let the code");
  });
});
