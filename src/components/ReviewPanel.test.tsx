import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Finding, LoopHold, PipelineView, Run, StepNow } from "../api";
import {
  finding,
  ISSUE,
  nowOf,
  pipeView,
  reviewedRun,
  stepNow,
  testedRun,
} from "../pipeline.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  retryStep: vi.fn(),
  sendFindings: vi.fn(),
  acceptFindings: vi.fn(),
  skipReview: vi.fn(),
  loopOn: vi.fn(),
  settleDisputes: vi.fn(),
  checkAgain: vi.fn(),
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

import PipelineTab from "./PipelineTab";

const go = {
  onOpenChat: vi.fn(),
  onOpenAnalysis: vi.fn(),
  onOpenDiff: vi.fn(),
  onOpenPulls: vi.fn(),
};
/** `live`: of the review. */
const show = async (
  run: Run,
  live: Partial<StepNow> = {},
  over: Partial<PipelineView> = {},
) => {
  const now = nowOf(run);
  now.steps.review = stepNow({ needs_you: true, ...live });
  api.getPipeline.mockResolvedValue({ ...pipeView(run), now, ...over });
  render(<PipelineTab issue={ISSUE} {...go} />);
  await act(async () => {});
};
const panel = (name = "Review") => screen.getByRole("region", { name });
const button = (name: string) =>
  within(panel()).getByRole<HTMLButtonElement>("button", { name });
const buttons = (name = "Review") =>
  within(panel(name))
    .getAllByRole("button")
    .map((b) => b.textContent);
const click = (name: string) =>
  act(async () => void fireEvent.click(button(name)));
const says = (text: string | RegExp, name = "Review") =>
  expect(panel(name).textContent).toMatch(text);

const DISPUTED: Finding["stand"] = {
  kind: "disputed",
  why: "It is meant so",
  insists: false,
};
const LOOP = { at: 1, analysis_at: 1, hold: null, fixes: true };

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.onPipelineChanged.mockResolvedValue(() => {});
});
afterEach(() => {
  cleanup();
  forgetKept();
  vi.resetAllMocks();
});

describe("the findings", () => {
  it("stand by repository, the gravest first", async () => {
    await show(
      reviewedRun({}, [
        finding(1, { severity: "minor" }),
        finding(2, { repo: "web", line: 0, end_line: 0 }),
        finding(3, { severity: "critical", fix: "Do this", checked: false }),
        finding(4, { end_line: 44 }),
      ]),
      { findings_to: "Implementer" },
    );
    const repos = within(panel()).getAllByRole("heading", { level: 4 });
    expect(repos.map((h) => h.textContent)).toEqual([
      "Found in api",
      "Found in web",
    ]);
    const all = within(panel()).getAllByRole("listitem");
    expect(all.map((li) => /R\d/.exec(li.textContent ?? "")?.[0])).toEqual([
      "R3",
      "R4",
      "R1",
      "R2",
    ]);
    expect(all[0].textContent).toMatch(/critical.*Title 3.*src\/key.go:30/);
    expect(all[0].textContent).toMatch(/Body 3.*Do this/);
    expect(all[0].textContent).toContain("not confirmed");
    expect(all[1].textContent).toContain("src/key.go:40–44");
    expect(all[3].textContent).toContain("src/key.go");
    expect(all[3].textContent).not.toContain(":0");
    await click("Send to Implementer");
    expect(api.sendFindings).toHaveBeenCalledWith("K-1", "review");
  });

  it("are drawn as text", async () => {
    await show(
      reviewedRun({}, [finding(1, { body: "<img src=x onerror=1>**b**" })]),
    );
    says("<img src=x onerror=1>**b**");
    expect(panel().querySelector("img")).toBeNull();
  });

  it("come with the answer, and with the round", async () => {
    await show(
      reviewedRun(
        {},
        [
          finding(1, { stand: { kind: "fixed" } }),
          finding(2, { stand: { kind: "agreed", why: "Not here" } }),
          finding(3, { stand: { ...DISPUTED, insists: true } }),
        ],
        { factory: LOOP, fixing: { rounds: 2, hold: null } },
      ),
    );
    says("Round 2 of 3");
    const all = within(panel()).getAllByRole("listitem");
    expect(all[0].textContent).toContain("Implementer: fixed");
    expect(all[1].textContent).toMatch(/You agreed with.*Not here/);
    expect(all[2].textContent).toMatch(/disputes it.*It is meant so/);
    expect(all[2].textContent).toContain("The reviewer insists");
  });

  it("wait for the other checks", async () => {
    await show(reviewedRun({ state: "found", why: null }, [finding(1)]), {
      needs_you: false,
    });
    fireEvent.click(screen.getByRole("button", { name: /^Review/ }));
    says("Another check is not settled yet");
    says("Title 1");
    expect(within(panel()).queryAllByRole("button")).toEqual([]);
  });
});

it("tells that nothing was found", async () => {
  const done = { state: "done", why: null } as const;
  const open = () =>
    fireEvent.click(screen.getByRole("button", { name: /^Review/ }));
  await show(reviewedRun(done), { needs_you: false });
  open();
  says("The last review found nothing.");
  cleanup();
  // What Manual QA has found is not the review's.
  await show(reviewedRun(done, [finding(1, { point: 1 })]), {
    needs_you: false,
  });
  open();
  says("The last review found nothing.");
});

describe("at work", () => {
  it.each([
    [null, "Prepares"],
    [["api", "find"], "Looks at api"],
    [["api", "synthesis"], "Verifies what it has found in api"],
    [["api", "verify"], "Verifies what it has found in api"],
  ] as const)("tells the stage %s", async (stage, text) => {
    const run = reviewedRun({ state: "working", why: null, result: null });
    await show(run, {
      needs_you: false,
      stage: stage && [stage[0], stage[1]],
    });
    says(text);
  });
});

describe("the loop has stopped", () => {
  const held = (hold: LoopHold) =>
    reviewedRun({ why: { kind: "loop", hold } }, [finding(1)], {
      factory: LOOP,
      fixing: { rounds: 3, hold },
    });

  it.each([
    ["rounds", /3 rounds/],
    ["no_commit", /committed nothing/],
    ["no_progress", /same place/],
    ["task_changed", /analysed again/],
  ] as const)("for %s", async (hold, text) => {
    await show(held(hold), { findings_to: "Implementer", can_loop: true });
    says(text);
    expect(buttons()).toEqual([
      "Send to Implementer",
      "Fix by itself again",
      "Accept as it is",
    ]);
    await click("Fix by itself again");
    expect(api.loopOn).toHaveBeenCalledWith("K-1");
  });

  it("the tests tell it as well", async () => {
    const why = { kind: "loop", hold: "no_progress" } as const;
    const run = { ...testedRun({ why }), factory: LOOP };
    const now = nowOf(run);
    now.steps["test-check"] = stepNow({ needs_you: true, can_loop: true });
    await show(run, {}, { now });
    says(/same place/, "Check the tests");
    expect(buttons("Check the tests")).toContain("Fix by itself again");
  });

  it("and can be set going later too", async () => {
    await show(reviewedRun(), { can_loop: true });
    expect(buttons()).toContain("Fix by itself again");
  });

  it("for the tokens", async () => {
    await show(reviewedRun({ why: { kind: "no_tokens" }, result: null }), {
      can_skip: true,
    });
    says("2.0M tokens");
    expect(buttons()).toEqual(["Review anyway", "Go on without a review"]);
    await click("Review anyway");
    expect(api.loopOn).toHaveBeenCalledWith("K-1");
    await click("Go on without a review");
    expect(api.skipReview).toHaveBeenCalledWith("K-1", "review");
  });
});

describe("disputes", () => {
  const both = () =>
    reviewedRun({}, [
      finding(1, { stand: DISPUTED }),
      finding(2, { stand: DISPUTED }),
    ]);

  it("are agreed with", async () => {
    await show(both(), { can_settle: true });
    expect(buttons()).toEqual([
      "Accept as it is",
      "Agree with the Implementer",
    ]);
    await click("Agree with the Implementer");
    expect(api.settleDisputes).toHaveBeenCalledWith("K-1", []);
  });

  it("or have to be fixed", async () => {
    await show(both(), { can_settle: true });
    const boxes = within(panel()).getAllByRole("checkbox", {
      name: "Have it fixed",
    });
    expect(boxes.length).toBe(2);
    fireEvent.click(boxes[1]);
    await click("Have 1 fixed");
    expect(api.settleDisputes).toHaveBeenCalledWith("K-1", [2]);
  });

  it("have no boxes before the others are decided about", async () => {
    await show(both(), { findings_to: "Implementer" });
    expect(within(panel()).queryAllByRole("checkbox")).toEqual([]);
    expect(buttons()).toEqual(["Send to Implementer", "Accept as it is"]);
  });
});

describe("a review that is not made", () => {
  it("without revmux", async () => {
    await show(reviewedRun({ why: { kind: "no_revmux" }, result: null }), {
      can_skip: true,
    });
    says("revmux is not installed");
    expect(buttons()).toEqual(["Try again", "Go on without a review"]);
    await click("Try again");
    expect(api.retryStep).toHaveBeenCalledWith("K-1", "review");
  });

  it("after a failure", async () => {
    const why = { kind: "failed", message: "it broke" } as const;
    await show(reviewedRun({ why, result: null }), { can_skip: true });
    says("it broke");
    expect(buttons()).toEqual(["Try again", "Go on without a review"]);
  });
});

describe("ready", () => {
  const ready = (review = {}, findings: Finding[] = [], over = {}): Run => {
    const run = reviewedRun(
      { state: "done", why: null, ...review },
      findings,
      over,
    );
    run.steps.ready = { ...run.steps.ready, state: "done" };
    return run;
  };
  const NAME = "Ready";

  it("tells what was reviewed and what is left", async () => {
    await show(
      ready(
        {},
        [
          finding(1, { severity: "minor" }),
          finding(2, { stand: { kind: "agreed", why: "Not here" } }),
          finding(3, { repo: "web" }),
        ],
        { factory: LOOP, fixing: { rounds: 2, hold: null } },
      ),
    );
    says(/api at 1234567.*web at fedcba0/, NAME);
    says("2 rounds of fixes", NAME);
    says(/Title 1.*Title 2|Title 2.*Title 1/, NAME);
    says("Not here", NAME);
    expect(panel(NAME).textContent).not.toContain("Not reviewed");
  });

  it("tells that nothing was reviewed", async () => {
    await show(ready({ skipped: true, result: null }));
    says("Not reviewed: you let the code go on without it", NAME);
    cleanup();
    // What was disputed or called fixed was not looked at again.
    await show(
      ready({ skipped: true, result: null }, [
        finding(1, { stand: DISPUTED }),
        finding(2, { stand: { kind: "fixed" } }),
      ]),
    );
    says(/Title 1.*It is meant so.*Title 2/, NAME);
    cleanup();
    const run = testedRun({ state: "done", why: null });
    run.steps.ready = { ...run.steps.ready, state: "done" };
    await show(run);
    says("Not reviewed: the factory had no review", NAME);
  });

  it("tells what was accepted", async () => {
    await show(ready({ accepted: true }, [finding(1)]));
    says("You accepted what the review found as it is", NAME);
  });

  it("tells that a branch has moved", async () => {
    await show(ready(), {}, { moved: ["api"] });
    says("Changed since the last check: api", NAME);
    const again = within(panel(NAME)).getByRole("button", {
      name: "Check again",
    });
    await act(async () => void fireEvent.click(again));
    expect(api.checkAgain).toHaveBeenCalledWith("K-1");
    cleanup();
    await show(ready());
    expect(buttons(NAME)).not.toContain("Check again");
  });
});
