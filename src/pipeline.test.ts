import { describe, expect, it } from "vitest";
import type { StepRun } from "./api";
import {
  bounds,
  cardsFor,
  choose,
  controls,
  defaultStep,
  edgePath,
  joined,
  spent,
  standing,
  stepLine,
  total,
} from "./pipeline";
import {
  codeRun,
  newPlace,
  pipeRun,
  placeThere,
  solution,
  stepRun,
} from "./pipeline.fixture";

describe("the diagram", () => {
  it("leads an edge from the right side to the left one", () => {
    expect(edgePath([0, 0], [128, 0])).toBe("M112 25C120 25,118 25,126 25");
    expect(edgePath([0, 0], [212, 100])).toBe("M112 25C161 25,161 125,210 125");
  });

  it("is as large as its steps need", () => {
    const { steps } = pipeRun().scheme;
    expect(bounds(steps)).toEqual({ width: 624, height: 50 });
    const low = { ...steps[1], pos: [128, 90] as [number, number] };
    expect(bounds([steps[0], low])).toEqual({ width: 240, height: 140 });
    const moved = { ...steps[0], pos: [-100, -10] as [number, number] };
    expect(bounds([moved, low])).toEqual({ width: 340, height: 150 });
    expect(bounds([])).toEqual({ width: 0, height: 0 });
  });
});

describe("stepLine", () => {
  const line = (over: Partial<StepRun>) => stepLine(stepRun(over), 10_000);
  it("says the state in words, with the time worked", () => {
    expect(line({})).toBe("waiting");
    expect(line({ state: "working", worked: 60, turn_since: 9_340 })).toBe(
      "● working · 12m",
    );
    // Between two turns the clock stands.
    expect(line({ state: "working", worked: 60, started_at: 1 })).toBe(
      "● working · 1m",
    );
    expect(line({ state: "working", silent: true, worked: 660 })).toBe(
      "● silent · 11m",
    );
    expect(line({ state: "needs_you" })).toBe("● needs you");
    expect(line({ state: "interrupted" })).toBe("● interrupted");
    expect(
      line({ state: "interrupted", why: { kind: "limit", until: 12_000 } }),
    ).toBe("● usage limit");
    expect(line({ state: "done", worked: 240 })).toBe("✓ done · 4m");
    expect(line({ state: "done" })).toBe("✓ done");
  });
});

it("tells how long", () => {
  expect(spent(45)).toBe("45s");
  expect(spent(750)).toBe("12m");
  expect(spent(4140)).toBe("1h09m");
});

it("sums the steps", () => {
  const run = codeRun({ worked: 100, tokens: 5, turn_since: 900 });
  expect(total(run)).toEqual({ seconds: 340, tokens: 310_005 });
  expect(total(run, 1000)).toEqual({ seconds: 440, tokens: 310_005 });
});

describe("defaultStep", () => {
  it("is the one that needs the user, else the one that works", () => {
    expect(defaultStep(pipeRun())).toBe("approval");
    expect(defaultStep(codeRun())).toBe("code");
    const working = pipeRun({
      solution: { state: "working" },
      approval: { state: "waiting", why: null },
    });
    expect(defaultStep(working)).toBe("solution");
  });
  it("is the solution when a new one is offered, whatever works", () => {
    expect(defaultStep(codeRun({}, { offered: solution("api") }))).toBe(
      "solution",
    );
  });
  it("is the ready page, else what stands, else what comes first", () => {
    expect(defaultStep(codeRun({ state: "done" }, {}, { state: "done" }))).toBe(
      "ready",
    );
    expect(defaultStep(codeRun({ state: "interrupted" }))).toBe("code");
    expect(defaultStep(codeRun({ state: "waiting" }))).toBe("code");
  });
});

describe("standing and controls", () => {
  const all = { pause: false, goOn: false, stop: false };
  it("offers only what the engine takes", () => {
    const waits = pipeRun();
    expect(standing(waits)).toBe("needs_you");
    expect(controls(waits)).toEqual({ ...all, pause: true });
    const works = codeRun();
    expect(standing(works)).toBe("working");
    expect(controls(works)).toEqual({ ...all, pause: true, stop: true });
    const stopped = codeRun(
      { state: "interrupted", why: { kind: "stopped" } },
      { paused: true },
    );
    expect(standing(stopped)).toBe("paused");
    expect(controls(stopped)).toEqual({ ...all, goOn: true });
    const restarted = codeRun({
      state: "interrupted",
      why: { kind: "restarted" },
    });
    expect(standing(restarted)).toBe("needs_you");
    expect(controls(restarted)).toEqual({ ...all, pause: true, goOn: true });
    // Goes on by itself.
    const limited = codeRun({
      state: "interrupted",
      why: { kind: "limit", until: 5 },
    });
    expect(standing(limited)).toBe("interrupted");
    expect(controls(limited)).toEqual({ ...all, pause: true });
    const ready = codeRun(
      { state: "done" },
      { paused: true },
      { state: "done" },
    );
    expect(standing(ready)).toBe("ready");
    expect(controls(ready)).toEqual(all);
    expect(standing({ ...ready, offered: solution("api") })).toBe("needs_you");
    expect(standing(codeRun({ state: "waiting" }))).toBe("waiting");
  });

  it("does not call the user to a paused pipeline of a done task", () => {
    const run = pipeRun({}, { paused: true });
    expect(standing(run)).toBe("needs_you");
    const issue = { ...run.issue, status_category: "done" };
    expect(standing({ ...run, issue })).toBe("paused");
    expect(standing({ ...run, issue, paused: false })).toBe("needs_you");
    const offered = codeRun(
      { state: "waiting" },
      { paused: true, offered: solution("api"), issue },
    );
    expect(standing(offered)).toBe("paused");
  });
});

describe("choose", () => {
  it("sends the plan as it came, and only another base", () => {
    const card = newPlace("api");
    const plan = card.state.kind === "new" ? card.state.plan : null;
    const choice = { repo: "api", plan, base: null, dir: null, branch: null };
    expect(choose(card, {})).toEqual({ choice });
    expect(choose(card, { "base/api": "master" })).toEqual({ choice });
    expect(choose(card, { "base/api": "release" })).toEqual({
      choice: { ...choice, base: "release" },
    });
    expect(choose(card, { "base/api": "gone" })).toEqual({
      problem: "Choose the branch to start from in api",
    });
    expect(choose(newPlace("api", null), {})).toEqual({
      problem: "Choose the branch to start from in api",
    });
  });

  it("names the worktree that is there and its branch", () => {
    const one = placeThere("api", { dir: "api", branch: "fix" });
    const choice = { repo: "api", plan: null, base: null };
    expect(choose(one, {})).toEqual({
      choice: { ...choice, dir: "api", branch: "fix" },
    });
    const two = placeThere("api", { dir: "api" }, { dir: "api-2" });
    expect(choose(two, {})).toEqual({ problem: "Choose a worktree of api" });
    expect(choose(two, { "dir/api": "api-2" })).toEqual({
      choice: { ...choice, dir: "api-2", branch: "K-1" },
    });
  });

  it("says why a repository cannot be approved", () => {
    const problem = (...trees: Parameters<typeof placeThere>[1][]) =>
      choose(placeThere("api", ...trees), {});
    expect(problem({ dir: "api", uncommitted: 2 })).toEqual({
      problem: "api has 2 uncommitted files: commit them or put them away",
    });
    expect(problem({ dir: "api", branch: "detached" })).toEqual({
      problem: "api is on no branch: check one out in /wt/K-1/api first",
    });
    expect(
      choose(
        {
          repo: "x",
          why: "",
          state: { kind: "problem", message: "x: there is no such repository" },
        },
        {},
      ),
    ).toEqual({ problem: "x: there is no such repository" });
  });
});

it("takes the cards of what is wanted, and tells of one that lacks", () => {
  const web = newPlace("web");
  const wanted = ["web", "api", "ui"].map((name) => ({ name, why: "new why" }));
  const places = [{ repo: "api", path: "/wt/K-1/api", start: "abc" }];
  const cards = cardsFor([newPlace("other"), web], wanted, places);
  expect(cards).toEqual([
    { ...web, why: "new why" },
    {
      repo: "ui",
      why: "new why",
      state: { kind: "problem", message: "ui: its worktree is not known" },
    },
  ]);
});

it("joins names", () => {
  expect(joined(["a"])).toBe("a");
  expect(joined(["a", "b"])).toBe("a and b");
  expect(joined(["a", "b", "c"])).toBe("a, b and c");
});
