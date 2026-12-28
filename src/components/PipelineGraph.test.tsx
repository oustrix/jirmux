import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { nowOf, pipeRun, solution, testedRun } from "../pipeline.fixture";
import PipelineGraph from "./PipelineGraph";

afterEach(cleanup);
const run = pipeRun();

it("tells the state of every step in words", () => {
  const onSelect = vi.fn();
  const { container } = render(
    <PipelineGraph
      scheme={run.scheme}
      at={{ run, now: nowOf(run) }}
      selected="approval"
      onSelect={onSelect}
    />,
  );
  const node = (name: RegExp) => screen.getByRole("button", { name });
  expect(node(/^Solution/).textContent).toBe("Solution✓ done · 4m");
  expect(node(/^Approval/).textContent).toBe("Approval● needs you");
  expect(node(/^Approval/).getAttribute("aria-pressed")).toBe("true");
  expect(node(/^Code/).getAttribute("aria-pressed")).toBe("false");
  expect(container.querySelectorAll("path.pl-edge")).toHaveLength(4);
  fireEvent.click(node(/^Code/));
  expect(onSelect).toHaveBeenCalledWith("code");
});

it("marks the solution when a new one is offered", () => {
  render(
    <PipelineGraph
      scheme={run.scheme}
      at={{ run: { ...run, offered: solution("api") }, now: nowOf(run) }}
      selected={null}
      onSelect={vi.fn()}
    />,
  );
  expect(screen.getByRole("button", { name: /new solution/ })).toBeTruthy();
});

it("shows who does what without a run, and nothing to click", () => {
  const { container } = render(<PipelineGraph scheme={run.scheme} />);
  expect(screen.queryAllByRole("button")).toEqual([]);
  const steps = [...container.querySelectorAll(".pl-node")];
  expect(steps.map((s) => s.textContent)).toEqual([
    "Analysisbuilt in",
    "Solutionarchitect",
    "Approvalyou",
    "Codeimplementer",
    "Readybuilt in",
  ]);
});

it("draws what is told while both work apart from the order", () => {
  const { container } = render(<PipelineGraph scheme={testedRun().scheme} />);
  expect(container.querySelectorAll(".pl-beside")).toHaveLength(1);
  expect(container.querySelectorAll(".pl-edge")).toHaveLength(8);
});
