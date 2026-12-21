import { cleanup, render, screen, waitFor } from "@testing-library/react";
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

  it("lists the analysis's repositories first, with their reasons", async () => {
    vi.mocked(listRepos).mockResolvedValue([
      { name: "api", path: "/r/api" },
      { name: "web", path: "/r/web" },
      { name: "cli", path: "/r/cli" },
    ]);
    const { container } = render(
      <RepoPicker
        existing={["cli"]}
        suggested={[
          { name: "web", why: "the form" },
          { name: "cli", why: "has a session" },
          { name: "gone", why: null },
        ]}
        outdated
        disabled={false}
        onPick={() => {}}
        onError={() => {}}
      />,
    );
    await screen.findByText("the form");
    expect(screen.getByText("Suggested by analysis · outdated")).toBeTruthy();
    const names = [...container.querySelectorAll(".repo-name-line")].map(
      (e) => e.textContent,
    );
    expect(names).toEqual(["web", "api"]);
    expect(screen.queryByText("has a session")).toBeNull();
  });

  it("shows no suggestion heading without suggestions", async () => {
    vi.mocked(listRepos).mockResolvedValue([{ name: "api", path: "/r/api" }]);
    renderPicker(() => {});
    await screen.findByText("api");
    expect(screen.queryByText(/Suggested by analysis/)).toBeNull();
  });
});
