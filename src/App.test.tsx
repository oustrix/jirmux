import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ getBoard: vi.fn() }));
vi.mock("./api", () => api);
vi.mock("./useSessionSummaries", () => ({ useSessionSummaries: () => ({}) }));
vi.mock("./useUpdater", () => ({ useUpdater: () => ({}) }));
vi.mock("./components/Board", () => ({
  default: () => <div>board</div>,
}));
vi.mock("./components/TaskPanel", () => ({ default: () => null }));
vi.mock("./components/Onboarding", () => ({
  default: ({ onDone }: { onDone: () => void }) => (
    <div>
      <h1>Connect to Jira</h1>
      <button type="button" onClick={onDone}>
        Open board
      </button>
    </div>
  ),
}));
vi.mock("./components/settings/SettingsScreen", () => ({
  default: ({ onClose }: { onClose: (changed: boolean) => void }) => (
    <div>
      <h1>Settings screen</h1>
      <button type="button" onClick={() => onClose(true)}>
        Close
      </button>
      <button type="button" onClick={() => onClose(false)}>
        Close unchanged
      </button>
    </div>
  ),
}));

import App from "./App";

const board = { issues: [], columns: [] };
const notConfigured = { code: "not_configured", message: "not configured" };
const cmdComma = () => fireEvent.keyDown(window, { key: ",", metaKey: true });

// Braces matter: a function returned from beforeEach runs as its teardown.
beforeEach(() => {
  api.getBoard.mockReset();
});
afterEach(cleanup);

describe("App", () => {
  it("not_configured shows onboarding", async () => {
    api.getBoard.mockRejectedValueOnce(notConfigured);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    expect(
      await screen.findByRole("heading", { name: "Connect to Jira" }),
    ).toBeTruthy();
  });

  it("onboarding done refreshes the board", async () => {
    api.getBoard.mockRejectedValueOnce(notConfigured);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    fireEvent.click(await screen.findByText("Open board"));
    await screen.findByText("board");
    expect(api.getBoard).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("Connect to Jira")).toBeNull();
  });

  it("keeps onboarding until done even when polling returns data", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      api.getBoard.mockRejectedValueOnce(notConfigured);
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      await screen.findByText("Connect to Jira");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_500);
      });
      // Polling pauses on not_configured: the board cannot cut it short.
      expect(api.getBoard).toHaveBeenCalledTimes(1);
      expect(screen.getByText("Connect to Jira")).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("Cmd+, opens settings when the board is loaded", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    cmdComma();
    expect(await screen.findByText("Settings screen")).toBeTruthy();
  });

  it("Cmd+, does nothing during onboarding", async () => {
    api.getBoard.mockRejectedValueOnce(notConfigured);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("Connect to Jira");
    cmdComma();
    expect(screen.queryByText("Settings screen")).toBeNull();
    expect(screen.getByText("Connect to Jira")).toBeTruthy();
  });

  it("closing settings without board changes does not refresh", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    cmdComma();
    const before = api.getBoard.mock.calls.length;
    fireEvent.click(await screen.findByText("Close unchanged"));
    await screen.findByText("board");
    expect(api.getBoard.mock.calls.length).toBe(before);
  });

  it("closing settings after board changes refreshes the board", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    cmdComma();
    const before = api.getBoard.mock.calls.length;
    fireEvent.click(await screen.findByText("Close"));
    await waitFor(() =>
      expect(api.getBoard.mock.calls.length).toBeGreaterThan(before),
    );
    await screen.findByText("board");
  });

  it("onboarding done shows Loading until the board arrives", async () => {
    let resolve: (b: typeof board) => void = () => {};
    api.getBoard.mockRejectedValueOnce(notConfigured);
    api.getBoard.mockReturnValueOnce(
      new Promise((r) => {
        resolve = r;
      }),
    );
    render(<App />);
    fireEvent.click(await screen.findByText("Open board"));
    expect(screen.queryByText("Connect to Jira")).toBeNull();
    expect(screen.getByText("Loading…")).toBeTruthy();
    expect(screen.queryByText("not configured")).toBeNull();
    await act(async () => resolve(board));
    expect(await screen.findByText("board")).toBeTruthy();
  });

  it("onboarding comes back if the board is still not configured", async () => {
    api.getBoard.mockRejectedValue(notConfigured);
    render(<App />);
    fireEvent.click(await screen.findByText("Open board"));
    await waitFor(() => expect(api.getBoard).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("Connect to Jira")).toBeTruthy();
  });
});
