import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnalysisState, AnalysisView, Issue } from "../api";

const api = vi.hoisted(() => ({
  getAnalysis: vi.fn(),
  runAnalysis: vi.fn(),
  cancelAnalysis: vi.fn(),
  onAnalysisProgress: vi.fn(),
  onAnalysisQueue: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("../api", () => api);

import AnalysisTab from "./AnalysisTab";

const issue: Issue = {
  key: "A-1",
  summary: "s",
  status: "In Progress",
  status_category: "indeterminate",
  issue_type: "Story",
  kind: "other",
  priority: null,
  updated: "",
  sprints: [],
};

const state = (p: Partial<AnalysisState> = {}): AnalysisState => ({
  key: "A-1",
  status: "done",
  cancelled_by_user: false,
  stage: null,
  task_hash: null,
  seen_updated: null,
  outdated: false,
  pending_hash: null,
  pending_since: null,
  started_at: null,
  finished_at: null,
  turns: 0,
  tokens_in: 0,
  tokens_out: 0,
  error: null,
  repos: [],
  select_notes: null,
  ...p,
});
const view = (p: Partial<AnalysisView> = {}): AnalysisView => ({
  state: state(),
  html: "<p>result</p>",
  queue_position: null,
  repo_root_set: true,
  auto_enabled: true,
  ...p,
});

let emit: (s: AnalysisState) => void;
let emitQueue: () => void;

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
  api.runAnalysis.mockResolvedValue(undefined);
  api.cancelAnalysis.mockResolvedValue(undefined);
  api.onAnalysisProgress.mockImplementation((cb) => {
    emit = cb;
    return Promise.resolve(() => {});
  });
  api.onAnalysisQueue.mockImplementation((cb) => {
    emitQueue = cb;
    return Promise.resolve(() => {});
  });
});
afterEach(cleanup);

describe("AnalysisTab", () => {
  it("shows_not_analysed_with_run", async () => {
    api.getAnalysis.mockResolvedValue(view({ state: null, html: null }));
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText("Not analysed yet")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Run" }));
    await waitFor(() => expect(api.runAnalysis).toHaveBeenCalledWith("A-1"));
  });

  it("shows_done_task_note", async () => {
    api.getAnalysis.mockResolvedValue(view({ state: null, html: null }));
    render(<AnalysisTab issue={{ ...issue, status_category: "done" }} />);
    expect(
      await screen.findByText("Not analysed: the task is done"),
    ).toBeTruthy();
  });

  it("shows_running_progress_line", async () => {
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({
          status: "running",
          stage: "deep",
          turns: 23,
          tokens_in: 600_000,
          tokens_out: 40_000,
          started_at: Date.now() / 1000 - 372,
        }),
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(
      await screen.findByText(
        /Running · deep analysis · 23 turns · 6m 1\ds · 640k tokens/,
      ),
    ).toBeTruthy();
  });

  it("shows_queue_position", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "queued" }), queue_position: 2 }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText("Queued (2 ahead)")).toBeTruthy();
  });

  it("rerun_calls_api", async () => {
    api.getAnalysis.mockResolvedValue(view());
    render(<AnalysisTab issue={issue} />);
    fireEvent.click(await screen.findByRole("button", { name: "Re-run" }));
    await waitFor(() => expect(api.runAnalysis).toHaveBeenCalledWith("A-1"));
    expect(screen.getByText("result")).toBeTruthy();
  });

  it("keeps_previous_result_during_new_run", async () => {
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({ status: "running", stage: "deep", turns: 3 }),
        html: "<p>old</p>",
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText(/Running · deep analysis/)).toBeTruthy();
    expect(screen.getByText("old")).toBeTruthy();
    cleanup();
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({ status: "queued" }),
        queue_position: 1,
        html: "<p>old</p>",
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText("Queued (1 ahead)")).toBeTruthy();
    expect(screen.getByText("old")).toBeTruthy();
  });

  it("newest_load_wins_over_out_of_order_response", async () => {
    let slow!: (v: AnalysisView) => void;
    api.getAnalysis
      .mockResolvedValueOnce(view({ state: state({ status: "running" }) }))
      .mockReturnValueOnce(new Promise((r) => (slow = r)))
      .mockResolvedValueOnce(view({ state: state({ status: "done" }) }));
    render(<AnalysisTab issue={issue} />);
    await screen.findByText(/Running/);
    act(() => emit(state({ status: "queued" })));
    act(() => emit(state({ status: "done" })));
    await screen.findByText("Analysed");
    await act(async () =>
      slow(view({ state: state({ status: "queued" }), queue_position: 1 })),
    );
    expect(screen.queryByText(/Queued/)).toBeNull();
    expect(screen.getByText("Analysed")).toBeTruthy();
  });

  it("cancel_and_rerun_visible_while_running", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "running", stage: "select" }) }),
    );
    render(<AnalysisTab issue={issue} />);
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(api.cancelAnalysis).toHaveBeenCalledWith("A-1"));
    fireEvent.click(screen.getByRole("button", { name: "Re-run" }));
    await waitFor(() => expect(api.runAnalysis).toHaveBeenCalledWith("A-1"));
  });

  it("run_and_cancel_while_queued_without_result", async () => {
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({ status: "queued" }),
        html: null,
        queue_position: 0,
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByRole("button", { name: "Cancel" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Run" })).toBeTruthy();
  });

  it("explains_missing_repo_root_and_disables_run", async () => {
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({ status: "failed", error: "x" }),
        repo_root_set: false,
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(
      await screen.findByText(
        "Choose a repository root in Settings to analyse tasks",
      ),
    ).toBeTruthy();
    expect(screen.queryByText(/Failed/)).toBeNull();
    const button = screen.getByRole("button", { name: "Re-run" });
    expect((button as HTMLButtonElement).disabled).toBe(true);
  });

  it("notes_when_automatic_analysis_is_off", async () => {
    api.getAnalysis.mockResolvedValue(view({ auto_enabled: false }));
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText("Automatic analysis is off")).toBeTruthy();
    const button = screen.getByRole("button", { name: "Re-run" });
    expect((button as HTMLButtonElement).disabled).toBe(false);
    cleanup();
    api.getAnalysis.mockResolvedValue(view());
    render(<AnalysisTab issue={issue} />);
    await screen.findByText("Analysed");
    expect(screen.queryByText("Automatic analysis is off")).toBeNull();
  });

  it("queued_reloads_when_the_queue_moves", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "queued" }), queue_position: 2 }),
    );
    render(<AnalysisTab issue={issue} />);
    await screen.findByText("Queued (2 ahead)");
    // Other tasks' progress says nothing about this one's place.
    act(() => emit(state({ key: "B-2", status: "running" })));
    expect(api.getAnalysis).toHaveBeenCalledTimes(1);
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "queued" }), queue_position: 1 }),
    );
    act(() => emitQueue());
    expect(await screen.findByText("Queued (1 ahead)")).toBeTruthy();
    expect(api.getAnalysis).toHaveBeenCalledTimes(2);
  });

  it("not_queued_ignores_queue_moves", async () => {
    api.getAnalysis.mockResolvedValue(view());
    render(<AnalysisTab issue={issue} />);
    await screen.findByText("Analysed");
    act(() => emitQueue());
    expect(api.getAnalysis).toHaveBeenCalledTimes(1);
  });

  it("shows_failed_error", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "failed", error: "boom" }), html: null }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(await screen.findByText("Failed: boom")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Run" })).toBeTruthy();
  });

  it("renders_marks_for_outdated_index_and_branch", async () => {
    api.getAnalysis.mockResolvedValue(
      view({
        state: state({
          outdated: true,
          repos: [
            ...["a", "b"].map((name) => ({
              name,
              branch: "master",
              head: "x",
              default_branch: "master",
              indexed: false,
              index_project: null,
              indexed_branch: null,
              why: null,
            })),
            {
              name: "api",
              branch: "feature/A-1",
              head: "x",
              default_branch: "master",
              indexed: true,
              index_project: "p",
              indexed_branch: "master",
              why: null,
            },
          ],
        }),
      }),
    );
    render(<AnalysisTab issue={issue} />);
    expect(
      await screen.findByText(/Task changed since this analysis/),
    ).toBeTruthy();
    expect(screen.getByText(/Analysed without code index: a, b/)).toBeTruthy();
    expect(
      screen.getByText(/api analysed on feature\/A-1, not master/),
    ).toBeTruthy();
    expect(
      screen.getByText(/api: index built on master, checkout on feature\/A-1/),
    ).toBeTruthy();
  });

  it("updates_on_progress_event", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "running", stage: "select", turns: 1 }) }),
    );
    render(<AnalysisTab issue={issue} />);
    await screen.findByText(/1 turns/);
    act(() => emit(state({ status: "running", stage: "deep", turns: 5 })));
    expect(await screen.findByText(/deep analysis · 5 turns/)).toBeTruthy();
    expect(api.getAnalysis).toHaveBeenCalledTimes(1);
  });

  it("reloads_when_status_changes_and_ignores_other_keys", async () => {
    api.getAnalysis.mockResolvedValue(
      view({ state: state({ status: "running" }) }),
    );
    render(<AnalysisTab issue={issue} />);
    await screen.findByText(/Running/);
    act(() => emit(state({ key: "B-2", status: "done" })));
    expect(api.getAnalysis).toHaveBeenCalledTimes(1);
    api.getAnalysis.mockResolvedValue(view());
    act(() => emit(state({ status: "done" })));
    expect(await screen.findByText("Analysed")).toBeTruthy();
    expect(api.getAnalysis).toHaveBeenCalledTimes(2);
  });
});
