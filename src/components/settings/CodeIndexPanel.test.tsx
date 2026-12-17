import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CodeIndexProgress } from "../../bindings/CodeIndexProgress";
import type { CodeIndexStatus } from "../../bindings/CodeIndexStatus";
import type { RepoIndex } from "../../bindings/RepoIndex";

const api = vi.hoisted(() => ({
  getCodeIndexStatus: vi.fn(),
  indexCodeRepos: vi.fn(),
  onCodeIndexProgress: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("../../api", () => api);

import CodeIndexPanel from "./CodeIndexPanel";

const repo = (name: string, over: Partial<RepoIndex> = {}): RepoIndex => ({
  name,
  path: `/root/${name}`,
  indexed: true,
  indexed_branch: "master",
  default_branch: "master",
  ...over,
});

const ok = (over: Partial<CodeIndexStatus> = {}): CodeIndexStatus => ({
  binary: { path: "/bin/codebase-memory-mcp", version: "0.13.0" },
  mcp: true,
  skill: true,
  agents: true,
  hooks: true,
  daemon: true,
  repos: [repo("a"), repo("b"), repo("c")],
  projects_error: null,
  indexing: false,
  ...over,
});

let progress: ((p: CodeIndexProgress) => void) | null = null;

beforeEach(() => {
  api.getCodeIndexStatus.mockReset().mockResolvedValue(ok());
  api.indexCodeRepos.mockReset().mockResolvedValue(undefined);
  api.openUrl.mockReset().mockResolvedValue(undefined);
  progress = null;
  api.onCodeIndexProgress.mockReset().mockImplementation(async (cb) => {
    progress = cb;
    return () => {
      progress = null;
    };
  });
});
afterEach(cleanup);

describe("CodeIndexPanel", () => {
  it("asks to choose a root when root is null", () => {
    render(<CodeIndexPanel root={null} />);
    expect(
      screen.getByText("Choose a repository root to check the code index"),
    ).toBeTruthy();
    expect(api.getCodeIndexStatus).not.toHaveBeenCalled();
  });

  it("shows install hint when binary is missing", async () => {
    api.getCodeIndexStatus.mockResolvedValue(
      ok({ binary: null, mcp: false, hooks: false, daemon: false }),
    );
    render(<CodeIndexPanel root="/root" />);
    expect(
      await screen.findByText("codebase-memory-mcp is not installed"),
    ).toBeTruthy();
    expect(screen.queryByText("Hooks")).toBeNull();
  });

  it("shows all checks and 'All 3 repositories indexed'", async () => {
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("All 3 repositories indexed")).toBeTruthy();
    expect(screen.getByText("codebase-memory-mcp 0.13.0")).toBeTruthy();
    expect(
      screen.getByText("MCP server registered in Claude Code"),
    ).toBeTruthy();
    expect(screen.getByText("Skill and agents")).toBeTruthy();
    expect(screen.getByText("Hooks")).toBeTruthy();
    expect(screen.getByText("Daemon running")).toBeTruthy();
    expect(screen.queryByText("codebase-memory-mcp install")).toBeNull();
    expect(screen.queryByText("Index missing")).toBeNull();
  });

  it("shows install command when hooks are missing", async () => {
    api.getCodeIndexStatus.mockResolvedValue(ok({ hooks: false }));
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("codebase-memory-mcp install")).toBeTruthy();
  });

  it("daemon not running is info with daemon start command", async () => {
    api.getCodeIndexStatus.mockResolvedValue(ok({ daemon: false }));
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("Daemon not running")).toBeTruthy();
    expect(screen.getByText("codebase-memory-mcp daemon start")).toBeTruthy();
    expect(screen.queryByText("codebase-memory-mcp install")).toBeNull();
  });

  it("shows projects_error instead of the repo list", async () => {
    api.getCodeIndexStatus.mockResolvedValue(
      ok({
        projects_error: "boom",
        repos: [repo("a", { indexed: false })],
      }),
    );
    render(<CodeIndexPanel root="/root" />);
    expect(
      await screen.findByText("Could not read the index: boom"),
    ).toBeTruthy();
    expect(screen.queryByText("Index missing")).toBeNull();
  });

  it("Index missing indexes only unindexed repos and reloads status", async () => {
    api.getCodeIndexStatus.mockResolvedValueOnce(
      ok({
        repos: [
          repo("a"),
          repo("b", { indexed: false }),
          repo("c", { indexed: false }),
        ],
      }),
    );
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("1 of 3 repositories indexed")).toBeTruthy();
    expect(screen.getByText("Not indexed: b, c")).toBeTruthy();
    fireEvent.click(screen.getByText("Index missing"));
    await waitFor(() =>
      expect(api.indexCodeRepos).toHaveBeenCalledWith(["b", "c"]),
    );
    act(() => progress?.({ repo: "c", done: 2, total: 2, error: null }));
    expect(await screen.findByText("All 3 repositories indexed")).toBeTruthy();
    expect(api.getCodeIndexStatus).toHaveBeenCalledTimes(2);
  });

  it("shows progress and per-repo failures from events", async () => {
    let finish: () => void = () => {};
    api.indexCodeRepos.mockReturnValue(
      new Promise<void>((r) => {
        finish = r;
      }),
    );
    api.getCodeIndexStatus.mockResolvedValue(
      ok({
        repos: [repo("b", { indexed: false }), repo("c", { indexed: false })],
      }),
    );
    render(<CodeIndexPanel root="/root" />);
    fireEvent.click(await screen.findByText("Index missing"));
    expect(await screen.findByText("Indexing 2 repositories…")).toBeTruthy();
    expect(
      (screen.getByText("Index missing") as HTMLButtonElement).disabled,
    ).toBe(true);
    await waitFor(() => expect(progress).not.toBeNull());
    act(() => progress?.({ repo: "b", done: 1, total: 2, error: "boom" }));
    expect(await screen.findByText("Indexed 1 of 2…")).toBeTruthy();
    expect(screen.getByText("Failed: b — boom")).toBeTruthy();
    await act(async () => finish());
    expect(screen.getByText("Failed: b — boom")).toBeTruthy();
  });

  it("shows an error when indexing cannot start", async () => {
    api.indexCodeRepos.mockRejectedValue({
      code: "error",
      message: "Indexing is already running",
    });
    api.getCodeIndexStatus.mockResolvedValue(
      ok({ repos: [repo("b", { indexed: false })] }),
    );
    render(<CodeIndexPanel root="/root" />);
    fireEvent.click(await screen.findByText("Index missing"));
    expect(await screen.findByText("Indexing is already running")).toBeTruthy();
  });

  it("shows a pass already running in the backend and disables the button", async () => {
    api.getCodeIndexStatus.mockResolvedValue(
      ok({ indexing: true, repos: [repo("b", { indexed: false })] }),
    );
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("Indexing in progress…")).toBeTruthy();
    expect(
      (screen.getByText("Index missing") as HTMLButtonElement).disabled,
    ).toBe(true);
  });

  it("keeps Index missing disabled until the fresh status arrives", async () => {
    let fresh: (s: CodeIndexStatus) => void = () => {};
    api.getCodeIndexStatus
      .mockResolvedValueOnce(ok({ repos: [repo("b", { indexed: false })] }))
      .mockReturnValueOnce(
        new Promise<CodeIndexStatus>((r) => {
          fresh = r;
        }),
      );
    render(<CodeIndexPanel root="/root" />);
    fireEvent.click(await screen.findByText("Index missing"));
    await waitFor(() => expect(progress).not.toBeNull());
    act(() => progress?.({ repo: "b", done: 1, total: 1, error: null }));
    await waitFor(() =>
      expect(api.getCodeIndexStatus).toHaveBeenCalledTimes(2),
    );
    expect(
      (screen.getByText("Index missing") as HTMLButtonElement).disabled,
    ).toBe(true);
    await act(async () => fresh(ok()));
    expect(await screen.findByText("All 3 repositories indexed")).toBeTruthy();
  });

  it("shows a failure to open the installation guide", async () => {
    api.getCodeIndexStatus.mockResolvedValue(ok({ binary: null }));
    api.openUrl.mockRejectedValue({ code: "error", message: "no browser" });
    render(<CodeIndexPanel root="/root" />);
    fireEvent.click(await screen.findByText("Installation guide"));
    expect(await screen.findByText("no browser")).toBeTruthy();
  });

  it("reloads status when a background pass finishes", async () => {
    api.getCodeIndexStatus.mockResolvedValueOnce(
      ok({ indexing: true, repos: [repo("b", { indexed: false })] }),
    );
    render(<CodeIndexPanel root="/root" />);
    await screen.findByText("Indexing in progress…");
    await waitFor(() => expect(progress).not.toBeNull());
    act(() => progress?.({ repo: "b", done: 1, total: 1, error: null }));
    expect(await screen.findByText("All 3 repositories indexed")).toBeTruthy();
    expect(api.getCodeIndexStatus).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("Indexing in progress…")).toBeNull();
  });

  it("lists feature-branch repos as info", async () => {
    api.getCodeIndexStatus.mockResolvedValue(
      ok({ repos: [repo("a", { indexed_branch: "feature/X" }), repo("b")] }),
    );
    render(<CodeIndexPanel root="/root" />);
    expect(
      await screen.findByText(
        "1 indexed on a feature branch, not the default one",
      ),
    ).toBeTruthy();
  });

  it("reloads when root changes", async () => {
    const { rerender } = render(<CodeIndexPanel root="/root" />);
    await screen.findByText("All 3 repositories indexed");
    rerender(<CodeIndexPanel root="/other" />);
    await waitFor(() =>
      expect(api.getCodeIndexStatus).toHaveBeenCalledTimes(2),
    );
  });

  it("shows a status load failure", async () => {
    api.getCodeIndexStatus.mockRejectedValue({
      code: "error",
      message: "nope",
    });
    render(<CodeIndexPanel root="/root" />);
    expect(await screen.findByText("nope")).toBeTruthy();
  });
});
