import { cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { listRepos } from "../api";
import RepoPicker from "./RepoPicker";

vi.mock("../api", () => ({ listRepos: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.mocked(listRepos).mockReset();
});

const renderPicker = (onError: (msg: string) => void) =>
  render(
    <RepoPicker
      existing={[]}
      disabled={false}
      onPick={() => {}}
      onError={onError}
    />,
  );

describe("RepoPicker", () => {
  it("reports an ApiError rejection by its message", async () => {
    vi.mocked(listRepos).mockRejectedValue({
      code: "error",
      message: "internal error: x",
    });
    const onError = vi.fn();
    renderPicker(onError);
    await waitFor(() =>
      expect(onError).toHaveBeenCalledWith("internal error: x"),
    );
  });

  it("reports an Error rejection by its message", async () => {
    vi.mocked(listRepos).mockRejectedValue(new Error("boom"));
    const onError = vi.fn();
    renderPicker(onError);
    await waitFor(() => expect(onError).toHaveBeenCalledWith("boom"));
  });
});
