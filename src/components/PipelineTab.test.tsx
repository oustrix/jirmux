import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ActiveChat,
  Decision,
  Hold,
  PipelineView,
  PlaceCard,
  Run,
  StepRun,
  WaitsFor,
} from "../api";
import { active } from "../chat.fixture";
import {
  codeRun,
  decision,
  ISSUE,
  newPlace,
  nowOf,
  partsRun,
  pipeRun,
  pipeView,
  placeThere,
  solution,
  stepNow,
  stepRun,
  testedRun,
} from "../pipeline.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  getPipeline: vi.fn(),
  startOver: vi.fn(),
  approveSolution: vi.fn(),
  sendBackSolution: vi.fn(),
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
  handOver: vi.fn(),
  onPipelineChanged: vi.fn(),
  pipelines: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("../api", () => api);
const dialog = vi.hoisted(() => ({ confirmClosePipeline: vi.fn() }));
vi.mock("../dialog", () => dialog);

import { begun } from "./ApprovalCard";
import { ChatSwitch } from "./ChatSwitcher";
import { solutionCard } from "./PipelinePanel";
import PipelineTab from "./PipelineTab";

const go = {
  onOpenChat: vi.fn(),
  onOpenAnalysis: vi.fn(),
  onOpenDiff: vi.fn(),
  onOpenPulls: vi.fn(),
};
/** What the backend says changed. */
let changed: (key: string) => void;
const tab = (issue = ISSUE) => <PipelineTab issue={issue} {...go} />;
const show = (view?: PipelineView) => {
  if (view) api.getPipeline.mockResolvedValue(view);
  return render(tab());
};
const button = (name: string | RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const found = (name: string | RegExp) =>
  screen.findByRole<HTMLButtonElement>("button", { name });
const click = (name: string | RegExp) => fireEvent.click(button(name));
const settle = () => act(async () => {});
const changes = async (view: PipelineView) => {
  api.getPipeline.mockResolvedValue(view);
  await act(async () => changed("K-1"));
};
const PLACES = [newPlace("api"), newPlace("web")];
const planOf = (c: PlaceCard) => (c.state.kind === "new" ? c.state.plan : null);
const chosen = (c: PlaceCard, base: string | null = null) => ({
  repo: c.repo,
  plan: planOf(c),
  base,
  dir: null,
  branch: null,
});
const see = (state: "visible" | "hidden") => {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  return act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
};

beforeEach(() => {
  for (const f of Object.values(api)) f.mockResolvedValue(undefined);
  api.onPipelineChanged.mockImplementation(async (cb) => {
    changed = cb;
    return () => {};
  });
});
afterEach(async () => {
  cleanup();
  await see("visible");
  forgetKept();
  vi.resetAllMocks();
});

describe("without a run", () => {
  it("hands the task over", async () => {
    show(pipeView(null));
    const start = await found("To factory");
    expect(screen.queryByRole("button", { name: /^Start/ })).toBeNull();
    // Also in place of a file that was not seen.
    api.getPipeline.mockResolvedValue(pipeView(pipeRun()));
    fireEvent.click(start);
    expect(api.handOver).toHaveBeenCalledWith(ISSUE, true);
    expect(await found(/^Approval/)).toBeTruthy();
  });

  it("says why it cannot start", async () => {
    show(
      pipeView(null, {
        can_start: "The task has to be analysed first",
        hand_over: null,
      }),
    );
    expect((await found("To factory")).disabled).toBe(true);
    expect(screen.getByText("The task has to be analysed first")).toBeTruthy();
  });

  it("starts anew after one that cannot be read", async () => {
    show(pipeView(null, { error: "run.json: bad" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "run.json: bad",
    );
    click("To factory");
    expect(api.handOver).toHaveBeenCalledWith(ISSUE, true);
    await settle();
  });

  it("asks again after a failure to load", async () => {
    api.getPipeline.mockRejectedValueOnce({ code: "error", message: "Oh" });
    show();
    expect((await screen.findByRole("alert")).textContent).toContain("Oh");
    api.getPipeline.mockResolvedValue(pipeView(null));
    click("Retry");
    expect(await found("To factory")).toBeTruthy();
  });
});

it("shows a run that could not be saved, with the error", async () => {
  show(pipeView(codeRun(), { error: "Cannot save the pipeline" }));
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Cannot save",
  );
  expect(button(/^Code/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "To factory" })).toBeNull();
});

describe("the approval", () => {
  const waits = (cards = PLACES, version = 3) => {
    const result = {
      kind: "solution" as const,
      ...solution(...cards.map((c) => c.repo)),
    };
    const run = pipeRun(
      { solution: { result } },
      { solution_version: version },
    );
    return pipeView(run, { cards });
  };

  it("sends what was shown", async () => {
    show(waits());
    expect(await screen.findByText("The plan")).toBeTruthy();
    expect(
      screen.getByText("Creates worktrees in api and web, starts Implementer"),
    ).toBeTruthy();
    fireEvent.change(screen.getByRole("combobox", { name: /web/ }), {
      target: { value: "release" },
    });
    api.getPipeline.mockResolvedValue(pipeView(codeRun()));
    click("Approve and start");
    click("Approve and start");
    expect(api.approveSolution.mock.calls).toEqual([
      ["K-1", 3, [chosen(PLACES[0]), chosen(PLACES[1], "release")], []],
    ]);
    // It moves on to what works now.
    await waitFor(() =>
      expect(button(/^Code/).getAttribute("aria-pressed")).toBe("true"),
    );
  });

  it("stays off until what follows the click is seen", async () => {
    show(waits());
    await found("Approve and start");
    let answer = (_: PipelineView) => {};
    api.getPipeline.mockReturnValue(
      new Promise((r) => {
        answer = r;
      }),
    );
    click("Approve and start");
    await settle();
    expect(button("Approve and start").disabled).toBe(true);
    click("Approve and start");
    expect(api.approveSolution).toHaveBeenCalledTimes(1);
    await act(async () => answer(waits()));
    expect(button("Approve and start").disabled).toBe(false);
  });

  it("names the worktree that is there", async () => {
    show(waits([placeThere("api", { dir: "api-fix", branch: "fix" })]));
    await found("Approve and start");
    expect(
      screen.getByText("Works in the worktree of api, starts Implementer"),
    ).toBeTruthy();
    click("Approve and start");
    expect(api.approveSolution).toHaveBeenCalledWith(
      "K-1",
      3,
      [{ repo: "api", plan: null, base: null, dir: "api-fix", branch: "fix" }],
      [],
    );
    await settle();
  });

  it.each<[string, PlaceCard, RegExp]>([
    [
      "a problem",
      {
        repo: "api",
        why: "",
        state: { kind: "problem", message: "api: there is no such repository" },
      },
      /no such repository/,
    ],
    [
      "uncommitted files",
      placeThere("api", { dir: "api", uncommitted: 2 }),
      /api has 2 uncommitted files/,
    ],
    [
      "no branch",
      placeThere("api", { dir: "api", branch: "detached" }),
      /api is on no branch/,
    ],
    ["no base", newPlace("api", null), /Choose the branch to start from/],
    [
      "no choice",
      placeThere("api", { dir: "a" }, { dir: "b" }),
      /Choose a worktree of api/,
    ],
  ])("is off with %s", async (_, card, why) => {
    show(waits([newPlace("web"), card]));
    const approve = await found("Approve and start");
    expect(approve.disabled).toBe(true);
    const line = document.getElementById(
      approve.getAttribute("aria-describedby") ?? "",
    );
    expect(line?.textContent).toMatch(why);
    expect(line?.className).toContain("err");
  });

  it("takes a chosen worktree of several", async () => {
    show(waits([placeThere("api", { dir: "a" }, { dir: "b" })]));
    await found("Approve and start");
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "b" } });
    click("Approve and start");
    expect(api.approveSolution.mock.calls[0][2][0].dir).toBe("b");
    await settle();
  });

  it("reads the plan again after an error, and keeps saying it", async () => {
    show(waits());
    await found("Approve and start");
    api.approveSolution.mockRejectedValue({
      code: "plan_changed",
      message: "changed",
    });
    api.getPipeline.mockResolvedValue(
      waits([placeThere("api", { dir: "api" })]),
    );
    click("Approve and start");
    expect(
      await screen.findByText(
        "Works in the worktree of api, starts Implementer",
      ),
    ).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain(
      "The plan has changed, please check again",
    );
    expect(button("Approve and start").disabled).toBe(false);

    api.approveSolution.mockRejectedValue({ code: "error", message: "disk" });
    const reads = api.getPipeline.mock.calls.length;
    click("Approve and start");
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("disk"),
    );
    expect(api.getPipeline.mock.calls.length).toBeGreaterThan(reads);
    await changes(waits());
    expect(screen.getByRole("alert").textContent).toContain("disk");
  });

  it("sends back only with a comment, which no reload loses", async () => {
    const { unmount } = show(waits());
    fireEvent.click(await found("Send back…"));
    expect(button("Send back").disabled).toBe(true);
    const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
    fireEvent.change(field(), { target: { value: "  " } });
    expect(button("Send back").disabled).toBe(true);
    fireEvent.change(field(), { target: { value: "Shorter" } });
    await changes(waits());
    expect(field().value).toBe("Shorter");
    unmount();
    show(waits());
    await found("Send back");
    expect(field().value).toBe("Shorter");
    api.sendBackSolution.mockRejectedValueOnce({
      code: "error",
      message: "No",
    });
    click("Send back");
    expect(await screen.findByText("No")).toBeTruthy();
    await waitFor(() => expect(button("Send back").disabled).toBe(false));
    expect(field().value).toBe("Shorter");
    click("Send back");
    expect(api.sendBackSolution).toHaveBeenLastCalledWith("K-1", "Shorter");
    await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
  });

  it("Escape closes the comment and does not leave the task", async () => {
    show(waits());
    fireEvent.click(await found("Send back…"));
    const field = screen.getByRole("textbox");
    fireEvent.change(field, { target: { value: "Half" } });
    expect(fireEvent.keyDown(field, { key: "Escape" })).toBe(false);
    expect(screen.queryByRole("textbox")).toBeNull();
    click("Send back…");
    expect(screen.getByRole<HTMLTextAreaElement>("textbox").value).toBe("Half");
  });

  it("opens the Architect's chat, and can start over", async () => {
    show(waits());
    fireEvent.click(await found("Discuss in chat"));
    expect(go.onOpenChat).toHaveBeenCalledWith("arch");
    expect(screen.getByText("with the current agents and steps")).toBeTruthy();
    click("Start over");
    expect(api.startOver).toHaveBeenCalledWith(ISSUE);
    await settle();
  });

  it("shows the questions of the solution", async () => {
    const run = pipeRun({
      solution: {
        result: {
          kind: "solution",
          ...solution("api"),
          questions: ["Which zone?", "Which zone?"],
        },
      },
    });
    show(pipeView(run, { cards: [newPlace("api")] }));
    expect(await screen.findAllByText("Which zone?")).toHaveLength(2);
  });
});

describe("a task in parts", () => {
  it("shows them on the card, with all their agents are sent", async () => {
    const parts = [
      { repo: "api", does: "Add <b>the field</b>", after: [] },
      { repo: "web", does: "Show it", after: ["api"] },
    ];
    const proposed = { ...solution("api", "web"), parts };
    const run = pipeRun({
      solution: { result: { kind: "solution", ...proposed } },
    });
    show(pipeView(run, { cards: PLACES }));
    expect(await screen.findByText("Add <b>the field</b>")).toBeTruthy();
    expect(screen.getByText("Show it")).toBeTruthy();
    expect(screen.getByText("after api")).toBeTruthy();
    expect(screen.getByText("at once")).toBeTruthy();
  });

  it("says whose step it is", async () => {
    show(pipeView(partsRun()));
    expect(
      await screen.findByText(/Implementer \(api\) is at work/),
    ).toBeTruthy();
    click(/^web/);
    expect(screen.getByText(/Implementer \(web\) · waiting/)).toBeTruthy();
  });
});

describe("decisions", () => {
  const final = decision(1, { reversible: false, why: "Data is lost" });
  const open = decision(2, { recommended: null });
  const clear = decision(3);
  const deciding = (decisions: Decision[] | null, over: Partial<Run> = {}) => {
    const solved = { ...solution("api"), decisions };
    const result = { kind: "solution" as const, ...solved };
    const run = pipeRun(
      { solution: { result } },
      { solution_version: 3, ...over },
    );
    return pipeView(run, { cards: [newPlace("api")] });
  };
  const taken = (
    decisions: Decision[],
    choices: Run["choices"],
    over: Partial<Run> = {},
  ) =>
    codeRun(
      {},
      {
        approved: { ...solution("api"), decisions },
        choices,
        solution_version: 3,
        ...over,
      },
    );
  const option = (name: string | RegExp) =>
    screen.getByRole<HTMLInputElement>("radio", { name });
  const group = (id: number) =>
    screen.getByRole("group", { name: new RegExp(`^Question ${id}`) });
  const line = (name: string) =>
    document.getElementById(button(name).getAttribute("aria-describedby") ?? "")
      ?.textContent;
  const sent = () => api.approveSolution.mock.calls[0][3];

  it("takes what is recommended for one that cannot be undone", async () => {
    show(deciding([final]));
    await found("Decide and start");
    expect(option(/^a1/).checked).toBe(true);
    expect(group(1).textContent).toContain("cannot be undone");
    expect(group(1).textContent).toContain("Data is lost");
    click("Decide and start");
    expect(sent()).toEqual([{ decision: 1, option: 1 }]);
    await settle();
  });

  it("waits for a choice where nothing is recommended", async () => {
    show(deciding([open]));
    expect((await found("Decide and start")).disabled).toBe(true);
    expect(line("Decide and start")).toBe("Choose an option: Question 2?");
    expect(option(/^a2/).checked || option(/^b2/).checked).toBe(false);
    fireEvent.click(option(/^b2/));
    click("Decide and start");
    expect(sent()).toEqual([{ decision: 2, option: 2 }]);
    await settle();
  });

  it("shows apart what is clear, and lets it be changed", async () => {
    show(deciding([clear, decision(4), final]));
    await found("Decide and start");
    expect(screen.getByText("Taken without you")).toBeTruthy();
    expect(screen.queryByRole("radio", { name: /^a3/ })).toBeNull();
    fireEvent.click(screen.getAllByRole("button", { name: /^Change/ })[0]);
    expect(option(/^a3/).checked).toBe(true);
    fireEvent.click(option(/^b3/));
    click("Decide and start");
    expect(sent()).toEqual([
      { decision: 3, option: 2 },
      { decision: 4, option: 1 },
      { decision: 1, option: 1 },
    ]);
    await settle();
  });

  it("starts as before when no decision is the user's", async () => {
    show(deciding([clear]));
    fireEvent.click(await found("Approve and start"));
    expect(sent()).toEqual([{ decision: 3, option: 1 }]);
    await settle();
  });

  it("a new version drops the choices and keeps the reply", async () => {
    show(deciding([open]));
    fireEvent.click(await found("Send back…"));
    const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
    fireEvent.change(field(), { target: { value: "Shorter" } });
    fireEvent.click(option(/^b2/));
    await changes(deciding([open]));
    expect(option(/^b2/).checked).toBe(true);
    await changes(deciding([open], { solution_version: 4 }));
    expect(option(/^b2/).checked).toBe(false);
    expect(button("Decide and start").disabled).toBe(true);
    expect(field().value).toBe("Shorter");
  });

  it("go with what is sent back, and the places stay", async () => {
    show(deciding([open, clear]));
    fireEvent.click(await found("Send back…"));
    expect(screen.queryByText(/options you chose go with it/)).toBeNull();
    fireEvent.click(option(/^b2/));
    fireEvent.change(screen.getByRole("combobox", { name: /api/ }), {
      target: { value: "release" },
    });
    expect(screen.getByText(/options you chose go with it/)).toBeTruthy();
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "Shorter" },
    });
    click("Send back");
    expect(api.sendBackSolution).toHaveBeenLastCalledWith(
      "K-1",
      "Shorter\n\nOptions I have chosen:\n- Question 2?: b2",
    );
    await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
    expect(option(/^b2/).checked).toBe(false);
    expect(
      screen.getByRole<HTMLSelectElement>("combobox", { name: /api/ }).value,
    ).toBe("release");
    // To factory minds it, until the default is chosen again.
    expect(begun(solutionCard("K-1"))).toBe("places");
    fireEvent.change(screen.getByRole("combobox", { name: /api/ }), {
      target: { value: "master" },
    });
    expect(begun(solutionCard("K-1"))).toBeNull();
  });

  it("tells that a new version has dropped them, also after a while elsewhere", async () => {
    const LOST = /options you chose for the solution before/;
    const { unmount } = show(deciding([open]));
    await found("Decide and start");
    fireEvent.click(option(/^b2/));
    expect(screen.queryByText(LOST)).toBeNull();
    unmount();
    show(deciding([open], { solution_version: 4 }));
    await found("Decide and start");
    expect(screen.getByText(LOST)).toBeTruthy();
    fireEvent.click(option(/^b2/));
    expect(screen.queryByText(LOST)).toBeNull();
  });

  it.each<[Hold, RegExp | null]>([
    [{ kind: "decisions" }, null],
    [{ kind: "questions" }, /has open questions/],
    [{ kind: "not_listed" }, /does not list its decisions/],
    [{ kind: "task_changed" }, /has changed or was analysed again/],
    [{ kind: "discussed" }, /chat went on after the solution/],
    [{ kind: "repos", names: ["api"] }, /the analysis did not pick api/],
    [
      { kind: "worktree", repo: "api", message: "There is one" },
      /There is one/,
    ],
  ])("says why it was not accepted by rule: %j", async (hold, text) => {
    const view = deciding(hold.kind === "not_listed" ? null : [final], {
      factory: { at: 1, analysis_at: 1, fixes: true, hold },
    });
    const result = view.run?.steps.solution.result;
    if (hold.kind === "questions" && result?.kind === "solution")
      result.questions = ["Which zone?"];
    show(view);
    await screen.findByText("The plan");
    const why = screen.queryByText(/^Not accepted by itself/);
    if (text) expect(why?.textContent).toMatch(text);
    else expect(why).toBeNull();
  });

  it("does not repeat a reason that a later solution no longer has", async () => {
    const factory: Run["factory"] = {
      at: 1,
      analysis_at: 1,
      fixes: true,
      hold: { kind: "questions" },
    };
    show({ ...deciding([clear], { factory }), hold: null });
    await found("Approve and start");
    expect(screen.queryByText(/^Not accepted by itself/)).toBeNull();
  });

  it("carries the user's choices over to an offer, and names the lost", async () => {
    const offered = { ...solution("api"), decisions: [clear, open] };
    show(
      pipeView(taken([], [], { offered }), {
        carried: {
          picks: [{ decision: 2, option: 2 }],
          lost: ["Old question?: x"],
        },
      }),
    );
    await found("Approve the new solution");
    expect(option(/^b2/).checked).toBe(true);
    expect(screen.getByText("You had chosen: Old question?: x")).toBeTruthy();
    click("Approve the new solution");
    expect(sent()).toEqual([
      { decision: 3, option: 1 },
      { decision: 2, option: 2 },
    ]);
    await settle();
  });

  const all = [
    clear,
    final,
    decision(4, { in_scope: false }),
    open,
    decision(5),
  ];
  const choices = [
    { decision: 3, option: 1, by_user: false },
    { decision: 1, option: 1, by_user: true },
    { decision: 4, option: 1, by_user: true },
    { decision: 2, option: 2, by_user: true },
    { decision: 5, option: 2, by_user: true },
  ];

  it("lists those taken, with whose they are", async () => {
    show(pipeView(taken(all, choices)));
    fireEvent.click(await found(/^Solution/));
    const rows = screen
      .getAllByRole("listitem")
      .map((li) => li.textContent?.replace("Change…", ""));
    expect(rows).toEqual([
      "Question 3? a3Taken: recommended, can be undone",
      "Question 1? a1Yours: cannot be undone",
      "Question 4? a4Yours: outside the task",
      "Question 2? b2Yours: no recommendation",
      "Question 5? b5Yours: can be undone",
    ]);
  });

  it("changes one that was taken", async () => {
    show(pipeView(taken([clear], [choices[0]])));
    fireEvent.click(await found(/^Solution/));
    click(/^Change/);
    expect(button("Take this one").disabled).toBe(true);
    fireEvent.click(option(/^b3/));
    expect(api.changeDecision).not.toHaveBeenCalled();
    click("Take this one");
    expect(api.changeDecision).toHaveBeenCalledWith("K-1", 3, 3, 2);
    await settle();
  });

  it("changes nothing while an offer waits, and says so", async () => {
    const offered = { ...solution("api"), decisions: [] };
    show(pipeView(taken([clear], [choices[0]], { offered })));
    expect((await found(/^Change/)).disabled).toBe(true);
    expect(
      screen.getByText(/First approve the new solution or keep the old one/),
    ).toBeTruthy();
  });

  it("lists them also when it is ready", async () => {
    const run = taken([clear], [choices[0]]);
    const done = stepRun({ state: "done" });
    run.steps = { ...run.steps, code: done, ready: done };
    show(pipeView(run, { now: { step: "ready", standing: "ready" } }));
    expect(
      await screen.findByText("Taken: recommended, can be undone"),
    ).toBeTruthy();
  });
});

describe("the factory", () => {
  const toFactory = () =>
    screen.queryAllByRole("button", { name: "To factory" });

  it("takes a task with what is chosen on the card of its solution", async () => {
    const result = { ...solution("api"), decisions: [decision(3)] };
    const run = pipeRun({}, { paused: true, factory: null });
    run.steps.solution.result = { kind: "solution", ...result };
    show(pipeView(run, { cards: PLACES }));
    fireEvent.click(await found(/^Change/));
    fireEvent.click(screen.getByRole("radio", { name: /^b3/ }));
    // The rule must not pass over the choice: there is no second button.
    expect(toFactory()).toHaveLength(1);
    expect(screen.getByText(/, starts /)).toBeTruthy();
    click("To factory");
    expect(api.approveSolution).toHaveBeenCalledWith(
      "K-1",
      run.solution_version,
      expect.anything(),
      [{ decision: 3, option: 2 }],
    );
    expect(api.handOver).not.toHaveBeenCalled();
    await settle();
  });

  it("asks for the approval of what it did not accept itself", async () => {
    show(pipeView(pipeRun()));
    expect(await found("Approve and start")).toBeTruthy();
    expect(toFactory()).toEqual([]);
  });

  it("takes a task whose solution is still being made", async () => {
    const { factory, ...run } = pipeRun({
      solution: { state: "working", result: null },
      approval: { state: "waiting", why: null },
    });
    show(pipeView({ ...run, factory: null }, { hand_over: "rule" }));
    fireEvent.click(await found("To factory"));
    expect(api.handOver).toHaveBeenCalledWith(ISSUE, false);
    await changes(pipeView({ ...run, factory }));
    expect(toFactory()).toEqual([]);
  });
});

describe("what is kept of a card", () => {
  const waits = (over: Partial<Run> = {}) =>
    pipeView(pipeRun({}, over), { cards: PLACES });
  const asks = (...names: string[]) =>
    pipeView(
      codeRun({
        state: "needs_you",
        why: { kind: "repos", repos: names.map((name) => ({ name, why: "" })) },
      }),
      { cards: names.map((name) => newPlace(name)) },
    );
  const offers = (version: number) =>
    pipeView(
      codeRun(
        {},
        { offered: solution("api", "ui"), solution_version: version },
      ),
      { cards: [newPlace("ui")] },
    );
  const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
  const base = (repo: string) =>
    screen.getByRole<HTMLSelectElement>("combobox", { name: new RegExp(repo) });
  const type = (value: string) =>
    fireEvent.change(field(), { target: { value } });
  const pick = (repo: string, value: string) =>
    fireEvent.change(base(repo), { target: { value } });
  const NOTICE = "The solution has changed since you opened it";

  it("is gone once the step got what it asked for", async () => {
    show(asks("web"));
    fireEvent.click(await found("Refuse…"));
    type("web is frozen");
    api.getPipeline.mockResolvedValue(asks("billing"));
    click("Add");
    await screen.findByText("billing");
    expect(screen.queryByRole("textbox")).toBeNull();
    await changes(asks("web"));
    expect(screen.queryByRole("textbox")).toBeNull();
    click("Refuse…");
    expect(field().value).toBe("");
  });

  it("is of the repositories asked for", async () => {
    show(asks("web"));
    fireEvent.click(await found("Refuse…"));
    type("web is frozen");
    await changes(asks("billing"));
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("is gone after Start over", async () => {
    show(waits());
    fireEvent.click(await found("Send back…"));
    type("Shorter");
    pick("web", "release");
    click("Start over");
    await waitFor(() => expect(button("Start over").disabled).toBe(false));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(base("web").value).toBe("master");
  });

  it("is gone once an offer was answered, also when the tab was left", async () => {
    const { unmount } = show(offers(4));
    await found("Keep the old one");
    pick("ui", "release");
    let end = () => {};
    api.dropOffer.mockReturnValue(
      new Promise<void>((r) => {
        end = r;
      }),
    );
    click("Keep the old one");
    expect(base("ui").value).toBe("release");
    unmount();
    await act(async () => end());
    show(offers(5));
    await found("Keep the old one");
    expect(base("ui").value).toBe("master");
  });

  it("stays after a failed answer and with a newer solution", async () => {
    show(waits());
    fireEvent.click(await found("Send back…"));
    type("Shorter");
    pick("web", "release");
    api.approveSolution.mockRejectedValue({ code: "error", message: "disk" });
    click("Approve and start");
    await screen.findByText("disk");
    await waitFor(() =>
      expect(button("Approve and start").disabled).toBe(false),
    );
    expect(screen.queryByText(NOTICE)).toBeNull();
    await changes(waits({ solution_version: 4 }));
    expect(field().value).toBe("Shorter");
    expect(base("web").value).toBe("release");
    expect(screen.getByText(NOTICE)).toBeTruthy();
  });

  it("says that the solution has changed, until the tab is left", async () => {
    const { unmount } = show(waits());
    await found("Approve and start");
    click(/^Solution/);
    await changes(waits({ solution_version: 4 }));
    click(/^Approval/);
    expect(screen.getByText(NOTICE)).toBeTruthy();
    unmount();
    show();
    await found("Approve and start");
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it("says it of an offer, but not of the one after an answer", async () => {
    show(offers(4));
    await found("Keep the old one");
    await changes(offers(5));
    expect(screen.getByText(NOTICE)).toBeTruthy();
    api.getPipeline.mockResolvedValue(offers(6));
    click("Keep the old one");
    await waitFor(() =>
      expect(button("Keep the old one").disabled).toBe(false),
    );
    expect(screen.queryByText(NOTICE)).toBeNull();
  });
});

describe("the steps", () => {
  it("shows a chosen one, and keeps it over a reload", async () => {
    show(pipeView(pipeRun(), { cards: PLACES }));
    fireEvent.click(await found(/^Solution/));
    expect(screen.getByText("The plan")).toBeTruthy();
    click("Open chat");
    expect(go.onOpenChat).toHaveBeenCalledWith("arch");
    await changes(pipeView(codeRun()));
    expect(button(/^Solution/).getAttribute("aria-pressed")).toBe("true");
    click(/^Analysis/);
    click("Open Analysis");
    expect(go.onOpenAnalysis).toHaveBeenCalled();
  });

  const needs = (why: StepRun["why"], state: StepRun["state"] = "needs_you") =>
    pipeView(codeRun({ state, why }));

  it.each<[string, PipelineView, RegExp, string]>([
    ["a question", needs({ kind: "question" }), /reply there/, "Open chat"],
    ["no result", needs({ kind: "no_block" }), /result/, "Try again"],
    [
      "a failure",
      needs({ kind: "failed", message: "It broke" }),
      /It broke/,
      "Try again",
    ],
    ["a stop in the chat", needs({ kind: "stopped" }), /stopped/, "Try again"],
    [
      "a deleted chat",
      needs({ kind: "chat_deleted" }),
      /The chat was deleted/,
      "Try again",
    ],
    [
      "a limit",
      needs({ kind: "limit", until: 1_800_000_000 }, "interrupted"),
      /usage limit.*15 Jan 2027, 11:00/,
      "Try now",
    ],
  ])("says the way out of %s", async (_, view, text, way) => {
    show(view);
    expect(await screen.findByText(text)).toBeTruthy();
    click(way);
    if (way === "Open chat") expect(go.onOpenChat).toHaveBeenCalledWith("impl");
    else expect(api.retryStep).toHaveBeenCalledWith("K-1", "code");
    await settle();
  });

  it("does not lead to a chat that was deleted", async () => {
    show(needs({ kind: "chat_deleted" }));
    await found("Try again");
    expect(screen.queryByRole("button", { name: "Open chat" })).toBeNull();
  });

  it("continues what jirmux's end interrupted", async () => {
    const run = codeRun({ state: "interrupted", why: { kind: "restarted" } });
    show(pipeView(run, { now: { can_continue: true } }));
    await screen.findByText(/jirmux was closed/);
    fireEvent.click(screen.getAllByRole("button", { name: "Continue" })[0]);
    expect(api.continuePipeline).toHaveBeenCalledWith("K-1");
    await settle();
  });

  it("says what a waiting step waits for", async () => {
    const waits = (code: WaitsFor) => {
      const ready = stepNow({ waits_for: "before" });
      const steps = { code: stepNow({ waits_for: code }), ready };
      const run = codeRun({ state: "waiting", chat: null });
      return pipeView(run, { now: { steps } });
    };
    show(waits("turn"));
    expect(await screen.findByText(/other tasks/)).toBeTruthy();
    click(/^Ready/);
    expect(screen.getByText(/the steps before it are done/)).toBeTruthy();
    await changes(waits("continue"));
    click(/^Code/);
    expect(screen.getByText(/paused/, { selector: "p" })).toBeTruthy();
    await changes(waits("task_done"));
    expect(screen.getByText(/The task is done in Jira/)).toBeTruthy();
  });

  it("shows a silent agent", async () => {
    const steps = { code: stepNow({ silent: true }) };
    show(pipeView(codeRun(), { now: { steps } }));
    expect(await screen.findByText(/for 10 minutes/)).toBeTruthy();
  });

  it("shows a text", async () => {
    const run = codeRun({ result: { kind: "text", text: "raw" } });
    show(pipeView(run, { text_html: { code: "<p>Rendered</p>" } }));
    expect(await screen.findByText("Rendered")).toBeTruthy();
  });
});

describe("Close", () => {
  beforeEach(() => {
    dialog.confirmClosePipeline.mockResolvedValue(true);
  });

  it("closes after a confirmation, and offers To factory again", async () => {
    show(pipeView(codeRun()));
    dialog.confirmClosePipeline.mockResolvedValueOnce(false);
    fireEvent.click(await found("Close"));
    await waitFor(() => expect(button("Close").disabled).toBe(false));
    expect(api.closePipeline).not.toHaveBeenCalled();
    api.getPipeline.mockResolvedValue(pipeView(null));
    click("Close");
    expect(await found("To factory")).toBeTruthy();
    expect(dialog.confirmClosePipeline).toHaveBeenCalledWith("K-1");
    expect(api.closePipeline).toHaveBeenCalledWith("K-1");
  });

  it("is there for a ready run and a broken one, not without any", async () => {
    show(pipeView(codeRun({ state: "done" }, {}, { state: "done" })));
    expect(await found("Close")).toBeTruthy();
    await changes(pipeView(null, { error: "run.json: bad" }));
    expect(button("Close")).toBeTruthy();
    await changes(pipeView(null));
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  });

  it("says why it could not", async () => {
    api.closePipeline.mockRejectedValue({ code: "busy", message: "Wait" });
    show(pipeView(codeRun()));
    fireEvent.click(await found("Close"));
    expect((await screen.findByRole("alert")).textContent).toContain("Wait");
    await settle();
  });
});

describe("what an agent's chat asks", () => {
  const withChats = (view: PipelineView, chats: ActiveChat[]) => {
    api.getPipeline.mockResolvedValue(view);
    const value = {
      chats,
      open: vi.fn(),
      pipelines: [],
      openPipeline: vi.fn(),
    };
    render(<ChatSwitch value={value}>{tab()}</ChatSwitch>);
  };

  it("is said in the tab, with the way there", async () => {
    const run = codeRun();
    const id = run.steps.code.chat ?? "";
    withChats(pipeView(run), [
      active("other", { state: "needs_you", asks: "permission" }),
      active(id, { state: "needs_you", asks: "permission" }),
    ]);
    const line = await screen.findByText("Implementer asks for a permission");
    expect(screen.getAllByText(/asks for/)).toHaveLength(1);
    fireEvent.click(line.parentElement?.querySelector("button") as Element);
    expect(go.onOpenChat).toHaveBeenCalledWith(id);
  });

  it("is not said of a chat that works", async () => {
    const run = codeRun();
    withChats(pipeView(run), [active(run.steps.code.chat ?? "")]);
    await found(/^Code/);
    expect(screen.queryByText(/asks for/)).toBeNull();
  });
});

describe("after the approval", () => {
  it("adds the repositories a step asks for, beside an offer", async () => {
    const asks: Partial<StepRun> = {
      state: "needs_you",
      why: { kind: "repos", repos: [{ name: "web", why: "the form" }] },
    };
    const run = codeRun(asks, { offered: solution("api", "ui") });
    const view = pipeView(run, { cards: [newPlace("ui"), newPlace("web")] });
    show(view);
    const add = await found("Add");
    expect(screen.getByText("the form")).toBeTruthy();
    expect(screen.queryByText("why ui")).toBeNull();
    fireEvent.click(add);
    expect(api.addPipelineRepos).toHaveBeenCalledWith("K-1", "code", [
      chosen(newPlace("web")),
    ]);
    await waitFor(() => expect(button("Add").disabled).toBe(false));
    click("Refuse…");
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "Not there" },
    });
    click("Refuse");
    expect(api.refusePipelineRepos).toHaveBeenCalledWith(
      "K-1",
      "code",
      "Not there",
    );
    await waitFor(() => expect(button("Add").disabled).toBe(false));

    click(/new solution/);
    expect(screen.getByText("A better plan")).toBeTruthy();
    expect(screen.queryByText("why web")).toBeNull();
    click("Approve the new solution");
    expect(api.approveSolution).toHaveBeenCalledWith(
      "K-1",
      3,
      [chosen(newPlace("ui"))],
      [],
    );
    await settle();
  });

  it("keeps the old solution, or takes one with no new worktree", async () => {
    show(pipeView(codeRun({}, { offered: solution("api") })));
    await found("Approve the new solution");
    expect(screen.getByText(/^No new worktrees/)).toBeTruthy();
    // The Implementer is sent this too.
    expect(screen.getByText("why api")).toBeTruthy();
    click("Keep the old one");
    expect(api.dropOffer).toHaveBeenCalledWith("K-1");
    await waitFor(() =>
      expect(button("Approve the new solution").disabled).toBe(false),
    );
    click("Approve the new solution");
    expect(api.approveSolution).toHaveBeenCalledWith("K-1", 3, [], []);
    await settle();
  });

  it("says that the task has changed, and does not start over", async () => {
    show(pipeView(codeRun({}, { task_changed: true })));
    expect(
      await screen.findByText(
        /The task has changed since the solution was approved/,
      ),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Start over" })).toBeNull();
  });

  it("has only the buttons the backend tells of", async () => {
    show(
      pipeView(codeRun(), { now: { standing: "paused", can_pause: false } }),
    );
    expect(await found("Stop")).toBeTruthy();
    expect(screen.getByText("paused")).toBeTruthy();
    for (const name of ["Pause", "Continue"])
      expect(screen.queryByRole("button", { name })).toBeNull();
  });

  it("pauses and stops", async () => {
    show(pipeView(codeRun({ worked: 600, tokens: 1_000_000 })));
    expect(await screen.findByText("14m · 1.3M tokens")).toBeTruthy();
    click("Stop");
    expect(api.stopPipeline).toHaveBeenCalledWith("K-1");
    await waitFor(() => expect(button("Pause").disabled).toBe(false));
    click("Pause");
    expect(api.pausePipeline).toHaveBeenCalledWith("K-1");
    await settle();
  });

  it("shows on the ready page what was done", async () => {
    const result: StepRun["result"] = {
      kind: "code",
      repos: [
        { repo: "api", done: "Fixed the check", deviations: ["No cache"] },
      ],
      answers: [],
    };
    show(
      pipeView(
        codeRun(
          { state: "done", result },
          {},
          { state: "done", finished_at: 2000 },
        ),
      ),
    );
    expect(await screen.findByText("Ready for you")).toBeTruthy();
    expect(screen.getByText(/Fixed the check/)).toBeTruthy();
    expect(screen.getByText(/No cache/)).toBeTruthy();
    expect(screen.getByText("The plan")).toBeTruthy();
    click("Open Diff");
    click("Open Pull requests");
    expect(go.onOpenDiff).toHaveBeenCalledTimes(1);
    expect(go.onOpenPulls).toHaveBeenCalledTimes(1);
  });
});

describe("loading", () => {
  it("asks only while it is on the screen, and anew when it is back", async () => {
    await see("hidden");
    const { unmount } = show(pipeView(codeRun()));
    await changes(pipeView(codeRun()));
    expect(api.getPipeline).not.toHaveBeenCalled();
    await see("visible");
    expect(api.getPipeline).toHaveBeenCalledTimes(1);
    await see("hidden");
    await changes(pipeView(pipeRun()));
    expect(api.getPipeline).toHaveBeenCalledTimes(1);
    await see("visible");
    expect(api.getPipeline).toHaveBeenCalledTimes(2);

    // Left while a click is answered.
    let end = () => {};
    api.pausePipeline.mockReturnValue(
      new Promise<void>((r) => {
        end = r;
      }),
    );
    click("Pause");
    unmount();
    await act(async () => end());
    expect(api.getPipeline).toHaveBeenCalledTimes(2);
  });

  it("ignores other tasks and answers that come late", async () => {
    show(pipeView(codeRun()));
    await found(/^Code/);
    let late = (_: PipelineView) => {};
    api.getPipeline.mockReturnValueOnce(
      new Promise((r) => {
        late = r;
      }),
    );
    await act(async () => changed("K-2"));
    expect(api.getPipeline).toHaveBeenCalledTimes(1);
    await act(async () => changed("K-1"));
    await changes(pipeView(null));
    await act(async () => late(pipeView(codeRun())));
    expect(await found("To factory")).toBeTruthy();
  });

  it("does not show the view of another task", async () => {
    const { rerender } = show(pipeView(codeRun()));
    await found(/^Code/);
    api.getPipeline.mockReturnValue(new Promise(() => {}));
    rerender(tab({ ...ISSUE, key: "K-2" }));
    expect(screen.queryByRole("button", { name: /^Code/ })).toBeNull();
    expect(api.getPipeline).toHaveBeenLastCalledWith("K-2");
  });
});

describe("code that changes stored data", () => {
  it("is shown before it goes on", async () => {
    api.goOnWithData.mockResolvedValue(undefined);
    const files = [
      { repo: "api", file: "db/migrations/1.sql", sign: "a migration" },
      { repo: "api", file: "store.go", sign: "DROP TABLE <a>" },
    ];
    const why = { kind: "stored_data", files } as const;
    show(pipeView(codeRun({ state: "needs_you", why })));
    const goOn = await found("Go on");
    expect(screen.getByText(/The code changes stored data/)).toBeTruthy();
    const items = screen.getAllByRole("listitem").map((li) => li.textContent);
    expect(items).toEqual([
      "api: db/migrations/1.sql · a migration",
      "api: store.go · DROP TABLE <a>",
    ]);
    expect(button("Open chat")).toBeTruthy();
    click("Open Diff");
    expect(go.onOpenDiff).toHaveBeenCalled();
    fireEvent.click(goOn);
    await settle();
    expect(api.goOnWithData.mock.calls).toEqual([["K-1", "code"]]);
  });
});

describe("the check of the tests", () => {
  const found_to = (run = testedRun()) =>
    pipeView(run, {
      now: {
        steps: {
          ...nowOf(run).steps,
          "test-check": stepNow({ findings_to: "Coder" }),
        },
      },
    });

  it("lists what was found and leaves it to the user", async () => {
    api.sendFindings.mockResolvedValue(undefined);
    show(found_to());
    const send = await found("Send to Coder");
    const items = screen.getAllByRole("listitem").map((li) => li.textContent);
    expect(items).toEqual([
      "✓ passed Empty is refused · TestEmpty",
      "✕ no test Old names stay · Only new ones",
      "TestOld",
    ]);
    expect(button("Open chat")).toBeTruthy();
    fireEvent.click(send);
    await settle();
    expect(api.sendFindings.mock.calls).toEqual([["K-1", "test-check"]]);
  });

  it("can be made again or accepted", async () => {
    api.retryStep.mockResolvedValue(undefined);
    api.acceptFindings.mockResolvedValue(undefined);
    show(pipeView(testedRun()));
    fireEvent.click(await found("Check again"));
    await settle();
    expect(api.retryStep.mock.calls).toEqual([["K-1", "test-check"]]);
    click("Accept as it is");
    await settle();
    expect(api.acceptFindings.mock.calls).toEqual([["K-1", "test-check"]]);
  });

  it("is on the page of a ready pipeline", async () => {
    const run = testedRun({ state: "done", why: null, accepted: true });
    run.steps.ready = { ...run.steps.ready, state: "done" };
    show(pipeView(run, { now: { step: "ready" } }));
    await found("Open Pull requests");
    expect(screen.getByText(/You accepted/)).toBeTruthy();
    expect(screen.getByText("TestEmpty")).toBeTruthy();
    expect(screen.getByText("The look of the form")).toBeTruthy();
  });

  it("keeps what was found while the plan is made anew", async () => {
    const run = testedRun();
    run.steps["test-plan"] = { ...run.steps["test-plan"], result: null };
    show(found_to(run));
    expect(await screen.findByText("TestEmpty")).toBeTruthy();
    expect(screen.queryByText(/nothing to check/)).toBeNull();
  });

  it("shows the plan by itself", async () => {
    show(pipeView(testedRun()));
    fireEvent.click(await found(/^Test plan/));
    expect(screen.getByText(/Empty is refused/).textContent).toBe(
      "Empty is refused · a key",
    );
  });
});
