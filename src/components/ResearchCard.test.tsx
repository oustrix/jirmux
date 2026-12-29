import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { draftKey } from "../chats";
import {
  ISSUE,
  pipeRun,
  pipeView,
  RESEARCH_VIEW,
  researchRun,
} from "../pipeline.fixture";
import { forgetKept, keep, peek } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  acceptResearch: vi.fn(),
  sendBackSolution: vi.fn(),
  handOver: vi.fn(),
  startOver: vi.fn(),
  approveSolution: vi.fn(),
  dropOffer: vi.fn(),
  addPipelineRepos: vi.fn(),
  refusePipelineRepos: vi.fn(),
  pausePipeline: vi.fn(),
  continuePipeline: vi.fn(),
  stopPipeline: vi.fn(),
  closePipeline: vi.fn(),
  retryStep: vi.fn(),
  sendFindings: vi.fn(),
  acceptFindings: vi.fn(),
  goOnWithData: vi.fn(),
  changeDecision: vi.fn(),
  pipelines: vi.fn(),
  openUrl: vi.fn(),
  onPipelineChanged: vi.fn(),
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
const write = vi.fn();
const show = async (view: ReturnType<typeof pipeView>) => {
  api.getPipeline.mockResolvedValue(view);
  render(<PipelineTab issue={ISSUE} {...go} />);
  await act(async () => {});
};
const research = (
  run = researchRun(),
  over: Parameters<typeof pipeView>[1] = {},
) =>
  show(
    pipeView(run, { research: RESEARCH_VIEW, solution_html: null, ...over }),
  );
const click = async (name: string) => {
  fireEvent.click(screen.getByRole("button", { name }));
  await act(async () => {});
};
const has = (name: string | RegExp) =>
  screen.queryByRole("button", { name }) !== null;

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.onPipelineChanged.mockResolvedValue(() => {});
  write.mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { write } });
  vi.stubGlobal(
    "ClipboardItem",
    class {
      constructor(public data: Record<string, Blob>) {}
    },
  );
});
afterEach(() => {
  cleanup();
  forgetKept();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

it("shows what to discuss, what was settled and the texts", async () => {
  await research();
  screen.getByText("Analyst has finished the research");
  screen.getByText("1 point still open");
  const point = screen.getByRole("region", { name: "Point 3" });
  const said = point.textContent ?? "";
  expect(said).toContain("3. Per project?");
  expect(said).toContain("Recommended: Resource");
  expect(within(point).getByText("quota").tagName).toBe("CODE");
  // A settled one keeps its number too.
  expect(screen.getByText("No").parentElement?.textContent).toBe(
    "2. New API? No",
  );
  screen.getByText("How it is");
  screen.getByText("For all");
  // There is nothing to make a worktree for.
  expect(screen.queryByText(/worktree/i)).toBeNull();
});

it("accepts the version the user saw", async () => {
  await research();
  await click("Accept");
  expect(api.acceptResearch).toHaveBeenCalledWith("K-1", 3);
});

it("sends it back with a comment", async () => {
  await research();
  await click("Send back…");
  fireEvent.change(screen.getByLabelText("What should be different?"), {
    target: { value: "Shorter" },
  });
  await click("Send back");
  expect(api.sendBackSolution).toHaveBeenCalledWith("K-1", "Shorter");
});

it("begins a message about a point, after what is typed there", async () => {
  await research();
  await click("Discuss");
  expect(go.onOpenChat).toHaveBeenCalledWith("ana");
  const about = 'About point 3 ("Per project?"): ';
  expect(peek(draftKey("ana"))).toBe(about);
  keep(draftKey("ana"), "Wait");
  await click("Discuss");
  expect(peek(draftKey("ana"))).toBe(`Wait\n\n${about}`);
});

it("copies the text for both modes of Jira's editor", async () => {
  await research();
  await click("Copy");
  const [[item]] = write.mock.calls[0];
  const said = (type: string) => (item.data[type] as Blob).text();
  expect(await said("text/plain")).toBe("h2. For all");
  expect(await said("text/html")).toBe("<h2>For all</h2>");
  expect(has("Copied")).toBe(true);
});

it("says when it could not copy", async () => {
  write.mockRejectedValue(new Error("not allowed"));
  await research();
  await click("Copy");
  screen.getByText("Not copied: not allowed");
  expect(has("Copy")).toBe(true);
});

it("ends with the text and no code", async () => {
  const done = { state: "done", why: null } as const;
  await research(researchRun({ approval: done, ready: done }));
  screen.getByText("Ready for you");
  expect(has("Copy") && has("Discuss in chat") && has("Start over")).toBe(true);
  expect(has(/Open (Diff|Pull requests)/)).toBe(false);
});

it("does not let a solution of another kind be approved", async () => {
  const run = pipeRun({}, { factory: null });
  await show(pipeView(run, { other_kind: true, hand_over: "rule" }));
  expect(has("Approve and start") || has("Send back…")).toBe(false);
  screen.getByText(/these steps are not for it/);
  await click("To factory");
  expect(api.handOver).toHaveBeenCalledWith(ISSUE, false);
});
