import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { pipeRun, solution } from "../pipeline.fixture";
import PipelineGraph from "./PipelineGraph";

afterEach(cleanup);
const run = pipeRun();

it("tells the state of every step in words", () => {
  const onSelect = vi.fn();
  const { container } = render(
    <PipelineGraph
      scheme={run.scheme}
      run={run}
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
      run={{ ...run, offered: solution("api") }}
      selected={null}
      onSelect={vi.fn()}
    />,
  );
  expect(screen.getByRole("button", { name: /new solution/ })).toBeTruthy();
});

it("shows who does what without a run", () => {
  render(
    <PipelineGraph scheme={run.scheme} selected={null} onSelect={vi.fn()} />,
  );
  expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
    "Analysisbuilt in",
    "Solutionarchitect",
    "Approvalyou",
    "Codeimplementer",
    "Readybuilt in",
  ]);
});
