import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnalysisState } from "./api";
import { useAnalysisStates } from "./useAnalysisStates";

const api = vi.hoisted(() => ({
  getAnalysisStates: vi.fn(),
  onAnalysisProgress: vi.fn(),
}));
vi.mock("./api", () => api);

let emit: (s: AnalysisState) => void;

beforeEach(() => {
  for (const f of Object.values(api)) f.mockReset();
  api.onAnalysisProgress.mockImplementation((cb) => {
    emit = cb;
    return Promise.resolve(() => {});
  });
});
afterEach(cleanup);

describe("useAnalysisStates", () => {
  it("useAnalysisStates_updates_on_event", async () => {
    api.getAnalysisStates.mockResolvedValue({
      "A-1": { status: "queued", outdated: false, has_result: false },
    });
    const { result } = renderHook(() => useAnalysisStates(["A-1", "A-2"]));
    await waitFor(() => expect(result.current["A-1"]?.status).toBe("queued"));
    expect(api.getAnalysisStates).toHaveBeenCalledTimes(1);
    expect(api.getAnalysisStates).toHaveBeenCalledWith(["A-1", "A-2"]);

    act(() =>
      emit({ key: "A-1", status: "done", outdated: true } as AnalysisState),
    );
    expect(result.current["A-1"]).toEqual({
      status: "done",
      outdated: true,
      has_result: true,
    });

    act(() =>
      emit({ key: "A-2", status: "running", outdated: false } as AnalysisState),
    );
    expect(result.current["A-2"]).toEqual({
      status: "running",
      outdated: false,
      has_result: false,
    });
  });

  it("keeps has_result of the previous summary when not done", async () => {
    api.getAnalysisStates.mockResolvedValue({
      "A-1": { status: "done", outdated: false, has_result: true },
    });
    const { result } = renderHook(() => useAnalysisStates(["A-1"]));
    await waitFor(() => expect(result.current["A-1"]).toBeDefined());
    act(() =>
      emit({ key: "A-1", status: "running", outdated: false } as AnalysisState),
    );
    expect(result.current["A-1"]?.has_result).toBe(true);
  });

  it("unchanged_summary_keeps_the_same_object", async () => {
    api.getAnalysisStates.mockResolvedValue({
      "A-1": { status: "running", outdated: false, has_result: false },
    });
    const { result } = renderHook(() => useAnalysisStates(["A-1"]));
    await waitFor(() => expect(result.current["A-1"]).toBeDefined());
    const before = result.current;
    act(() =>
      emit({ key: "A-1", status: "running", outdated: false } as AnalysisState),
    );
    expect(result.current).toBe(before);
  });

  it("event_during_load_keeps_snapshot_for_other_keys", async () => {
    let resolve: (v: unknown) => void = () => {};
    api.getAnalysisStates.mockReturnValue(new Promise((r) => (resolve = r)));
    const { result } = renderHook(() => useAnalysisStates(["A-1", "A-2"]));
    await waitFor(() => expect(api.onAnalysisProgress).toHaveBeenCalled());
    await act(async () => {
      await Promise.resolve();
      emit({ key: "A-1", status: "running", outdated: false } as AnalysisState);
    });
    await act(async () =>
      resolve({
        "A-1": { status: "queued", outdated: false, has_result: false },
        "A-2": { status: "done", outdated: false, has_result: true },
      }),
    );
    expect(result.current["A-1"]?.status).toBe("running");
    expect(result.current["A-2"]?.status).toBe("done");
  });
});
