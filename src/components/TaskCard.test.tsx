import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnalysisSummary, Issue } from "../api";
import TaskCard from "./TaskCard";

afterEach(cleanup);

const issue = {
  key: "A-1",
  summary: "s",
  issue_type: "Task",
  priority: null,
} as unknown as Issue;

function card(analysis?: AnalysisSummary) {
  return render(
    <TaskCard
      issue={issue}
      count={0}
      latest={null}
      analysis={analysis}
      onSelect={vi.fn()}
    />,
  ).container.querySelector(".analysis-dot");
}

describe("TaskCard analysis dot", () => {
  it("card_shows_outdated_dot_title", () => {
    const dot = card({ status: "done", outdated: true, has_result: true });
    expect(dot?.classList.contains("outdated")).toBe(true);
    expect(dot?.getAttribute("title")).toBe("Analysis outdated");
    expect(dot?.textContent).toBe("");
  });

  it("maps statuses", () => {
    const s = (status: AnalysisSummary["status"], has_result = false) =>
      card({ status, outdated: false, has_result });
    expect(s("queued")?.getAttribute("title")).toBe("Analysis queued");
    expect(s("running")?.getAttribute("title")).toBe("Analysing…");
    expect(s("done", true)?.getAttribute("title")).toBe("Analysed");
    expect(s("failed")?.getAttribute("title")).toBe("Analysis failed");
    expect(s("cancelled")).toBeNull();
    expect(s("cancelled", true)?.classList.contains("done")).toBe(true);
    expect(card()).toBeNull();
  });
});
