import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";
import RepoPicker from "./RepoPicker";
import { listRepos } from "../api";

vi.mock("../api", () => ({ listRepos: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.mocked(listRepos).mockReset();
});

const renderPicker = (onError: (msg: string) => void) =>
  render(<RepoPicker existing={[]} disabled={false} onPick={() => {}} onError={onError} />);

describe("RepoPicker", () => {
  it("reports an ApiError rejection by its message", async () => {
    vi.mocked(listRepos).mockRejectedValue({ code: "error", message: "внутренняя ошибка: x" });
    const onError = vi.fn();
    renderPicker(onError);
    await waitFor(() => expect(onError).toHaveBeenCalledWith("внутренняя ошибка: x"));
  });

  it("reports an Error rejection by its message", async () => {
    vi.mocked(listRepos).mockRejectedValue(new Error("boom"));
    const onError = vi.fn();
    renderPicker(onError);
    await waitFor(() => expect(onError).toHaveBeenCalledWith("boom"));
  });
});
