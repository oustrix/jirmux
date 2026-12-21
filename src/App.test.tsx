import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const menu = vi.hoisted(() => ({ openSettings: () => {} }));
const api = vi.hoisted(() => ({
  getBoard: vi.fn(),
  connectJira: vi.fn(),
  onOpenSettings: async (cb: () => void) => {
    menu.openSettings = cb;
    return () => {};
  },
}));
vi.mock("./api", () => api);
vi.mock("./useAnalysisStates", () => ({ useAnalysisStates: () => ({}) }));
vi.mock("./useSessionSummaries", () => ({ useSessionSummaries: () => ({}) }));
vi.mock("./useUpdater", () => ({ useUpdater: () => ({}) }));
vi.mock("./components/Board", () => ({
  default: ({
    error,
    onView,
    onSelect,
  }: {
    error: string | null;
    onView: (v: string) => void;
    onSelect: (i: { key: string }) => void;
  }) => (
    <div>
      <button type="button" onClick={() => onSelect({ key: "A-1" })}>
        Open from board
      </button>
      board{error && <span> error: {error}</span>}
      <button type="button" onClick={() => onView("planning")}>
        To planning
      </button>
    </div>
  ),
}));
let planningMounts = 0;
vi.mock("./components/PlanningView", async () => {
  const { useEffect } = await vi.importActual<typeof import("react")>("react");
  return {
    default: ({
      active,
      onView,
      onSelect,
      settingsError,
    }: {
      active: boolean;
      onSelect: (key: string) => void;
      onView: (v: string) => void;
      settingsError: string | null;
    }) => {
      useEffect(() => {
        planningMounts++;
      }, []);
      return (
        <div>
          planning{active && <span>polling</span>}
          <button type="button" onClick={() => onSelect("A-1")}>
            Open from planning
          </button>
          {settingsError && <span> error: {settingsError}</span>}
          <button type="button" onClick={() => onView("board")}>
            To board
          </button>
        </div>
      );
    },
  };
});
vi.mock("./components/TaskView", () => ({
  default: ({ onBack }: { onBack: () => void }) => (
    <button type="button" onClick={onBack}>
      Back
    </button>
  ),
}));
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
vi.mock("./components/settings/SettingsScreen", async () => {
  const { useSyncExternalStore } =
    await vi.importActual<typeof import("react")>("react");
  const Status = ({ jira }: { jira: JiraStore }) => (
    <span>
      jira {useSyncExternalStore(jira.subscribe, jira.getView).status}
    </span>
  );
  return {
    default: ({
      onClose,
      jira,
    }: {
      onClose: (changed: boolean) => void;
      jira: JiraStore;
    }) => (
      <div>
        <h1>Settings screen</h1>
        <Status jira={jira} />
        <button
          type="button"
          onClick={() =>
            jira.apply({
              url: "https://new",
              token: "",
              insecure: false,
              savedUrl: "https://old",
            })
          }
        >
          Apply Jira
        </button>
        <button type="button" onClick={() => onClose(true)}>
          Close
        </button>
        <button type="button" onClick={() => onClose(false)}>
          Close unchanged
        </button>
      </div>
    ),
  };
});

import App from "./App";
import type { JiraStore } from "./jiraStore";
import { stubScrolling, swipeTo } from "./pager.fixture";

const board = { issues: [], columns: [] };
const notConfigured = { code: "not_configured", message: "not configured" };
/** The text of the page on screen. */
const onScreen = () =>
  document.querySelector(".page:not([inert])")?.textContent ?? "";
/** "Settings…" chosen in the app menu, by a click or Cmd+,. */
const chooseSettings = () => act(() => menu.openSettings());

// Braces matter: a function returned from beforeEach runs as its teardown.
beforeEach(() => {
  stubScrolling();
  api.getBoard.mockReset();
  api.connectJira.mockReset();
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

  it("switches between the board and planning", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    fireEvent.click(await screen.findByText("To planning"));
    expect(onScreen()).toMatch(/^planning/);
    fireEvent.click(screen.getByText("To board"));
    expect(onScreen()).toContain("board");
  });

  describe("swipes", () => {
    const withTask = { issues: [{ key: "A-1" }], columns: [] };
    const swipe = (pages: number) =>
      act(() =>
        swipeTo(document.querySelector(".pager") as HTMLElement, pages),
      );
    const start = async () => {
      api.getBoard.mockResolvedValue(withTask);
      render(<App />);
      await screen.findByText("board");
    };

    it("move between the board and planning, which polls only on screen", async () => {
      await start();
      expect(screen.queryByText("polling")).toBeNull();
      swipe(1);
      expect(onScreen()).toMatch(/^planning/);
      expect(screen.getByText("polling")).toBeTruthy();
      swipe(0);
      expect(onScreen()).toContain("board");
      expect(screen.queryByText("polling")).toBeNull();
    });

    it("leave a task for the board; swiping on goes to planning", async () => {
      await start();
      fireEvent.click(screen.getByText("Open from board"));
      expect(onScreen()).toBe("Back");
      swipe(0.4); // still under the fingers: the task must not vanish yet
      expect(onScreen()).toContain("board");
      expect(screen.getByText("Back")).toBeTruthy();
      swipe(0);
      expect(screen.queryByText("Back")).toBeNull();
      swipe(1);
      expect(onScreen()).toMatch(/^planning/);
    });

    it("leave a task for planning when it was opened there", async () => {
      await start();
      swipe(1);
      fireEvent.click(screen.getByText("Open from planning"));
      expect(onScreen()).toBe("Back");
      swipe(1);
      expect(onScreen()).toMatch(/^planning/);
      expect(screen.queryByText("Back")).toBeNull();
    });

    it("the Back button returns to the view too", async () => {
      await start();
      swipe(1);
      fireEvent.click(screen.getByText("Open from planning"));
      fireEvent.click(screen.getByText("Back"));
      expect(onScreen()).toMatch(/^planning/);
      expect(screen.queryByText("Back")).toBeNull();
    });

    describe("before a closed task has slid away", () => {
      const closing = async () => {
        await start();
        fireEvent.click(screen.getByText("Open from board"));
        const strip = document.querySelector(".pager") as HTMLElement;
        strip.scrollTo = () => {}; // the smooth scroll is still on its way
        fireEvent.click(screen.getByText("Back"));
        expect(onScreen()).toContain("board");
      };

      it("planning can be chosen", async () => {
        await closing();
        fireEvent.click(screen.getByText("To planning"));
        expect(onScreen()).toMatch(/^planning/);
        expect(screen.queryByText("Back")).toBeNull();
      });

      it("settings drop it", async () => {
        await closing();
        chooseSettings();
        fireEvent.click(await screen.findByText("Close unchanged"));
        expect(onScreen()).toContain("board");
        expect(screen.queryByText("Back")).toBeNull();
      });
    });

    it("a task stays open over settings", async () => {
      await start();
      fireEvent.click(screen.getByText("Open from board"));
      chooseSettings();
      fireEvent.click(await screen.findByText("Close unchanged"));
      expect(onScreen()).toBe("Back");
    });

    it("a task that left the sprint closes on its view", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        await start();
        fireEvent.click(screen.getByText("Open from board"));
        api.getBoard.mockResolvedValue(board);
        await act(async () => {
          await vi.advanceTimersByTimeAsync(10_500);
        });
        expect(screen.queryByText("Back")).toBeNull();
        expect(onScreen()).toContain("board");
      } finally {
        vi.useRealTimers();
      }
    });
  });

  it("the Settings menu item opens settings when the board is loaded", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    chooseSettings();
    expect(await screen.findByText("Settings screen")).toBeTruthy();
  });

  it("the Settings menu item does nothing during onboarding", async () => {
    api.getBoard.mockRejectedValueOnce(notConfigured);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("Connect to Jira");
    chooseSettings();
    expect(screen.queryByText("Settings screen")).toBeNull();
    expect(screen.getByText("Connect to Jira")).toBeTruthy();
  });

  it("closing settings without board changes does not refresh", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    chooseSettings();
    const before = api.getBoard.mock.calls.length;
    fireEvent.click(await screen.findByText("Close unchanged"));
    await screen.findByText("board");
    expect(api.getBoard.mock.calls.length).toBe(before);
  });

  it("closing settings after board changes refreshes the board", async () => {
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("board");
    chooseSettings();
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

  describe("closing settings while a Jira check runs", () => {
    const pendingConnect = () => {
      const p = { resolve: () => {}, reject: (_: unknown) => {} };
      api.connectJira.mockReturnValueOnce(
        new Promise<void>((res, rej) => {
          p.resolve = res;
          p.reject = rej;
        }),
      );
      return p;
    };
    const closeDuringCheck = async () => {
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      await screen.findByText("board");
      chooseSettings();
      fireEvent.click(await screen.findByText("Apply Jira"));
      fireEvent.click(screen.getByText("Close unchanged"));
      await screen.findByText("board");
      return api.getBoard.mock.calls.length;
    };

    it("refreshes the board once the check succeeds", async () => {
      const job = pendingConnect();
      const before = await closeDuringCheck();
      expect(api.getBoard.mock.calls.length).toBe(before);
      await act(async () => job.resolve());
      await waitFor(() =>
        expect(api.getBoard.mock.calls.length).toBe(before + 1),
      );
      expect(screen.queryByText(/error:/)).toBeNull();
    });

    it("shows a failure on the planning tab too", async () => {
      const job = pendingConnect();
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      fireEvent.click(await screen.findByText("To planning"));
      chooseSettings();
      fireEvent.click(await screen.findByText("Apply Jira"));
      fireEvent.click(screen.getByText("Close unchanged"));
      await screen.findByText("planning");
      await act(async () => job.reject({ code: "error", message: "HTTP 500" }));
      expect(onScreen()).toMatch(/^planning.*not saved: HTTP 500/);
    });

    it("restarts the planning tab once new settings are saved", async () => {
      const job = pendingConnect();
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      fireEvent.click(await screen.findByText("To planning"));
      chooseSettings();
      fireEvent.click(await screen.findByText("Apply Jira"));
      fireEvent.click(screen.getByText("Close unchanged"));
      await screen.findByText("planning");
      const before = planningMounts;
      await act(async () => job.resolve());
      await waitFor(() => expect(planningMounts).toBe(before + 1));
    });

    it("shows a failure on the board without refreshing", async () => {
      const job = pendingConnect();
      const before = await closeDuringCheck();
      await act(async () => job.reject({ code: "error", message: "HTTP 500" }));
      expect(onScreen()).toContain("Jira settings not saved: HTTP 500");
      expect(api.getBoard.mock.calls.length).toBe(before);
      // Settings show the failure themselves; the board drops it.
      chooseSettings();
      fireEvent.click(await screen.findByText("Close unchanged"));
      await screen.findByText("board");
      expect(screen.queryByText(/Jira settings not saved/)).toBeNull();
    });

    it("leaves a check that ends while settings are open to the screen", async () => {
      api.connectJira.mockResolvedValue(undefined);
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      await screen.findByText("board");
      chooseSettings();
      const before = api.getBoard.mock.calls.length;
      await act(async () => {
        fireEvent.click(await screen.findByText("Apply Jira"));
      });
      expect(api.getBoard.mock.calls.length).toBe(before);
    });
  });

  describe("a finished Jira check lasts one settings visit", () => {
    const reopen = async () => {
      fireEvent.click(screen.getByText("Close unchanged"));
      await screen.findByText("board");
      chooseSettings();
      await screen.findByText("Settings screen");
    };

    for (const [name, settle, status] of [
      ["success", () => Promise.resolve(), "ok"],
      [
        "failure",
        () => Promise.reject({ code: "error", message: "x" }),
        "error",
      ],
    ] as const) {
      it(`a ${name} seen in settings is gone after closing them`, async () => {
        api.connectJira.mockImplementationOnce(settle);
        api.getBoard.mockResolvedValue(board);
        render(<App />);
        await screen.findByText("board");
        chooseSettings();
        await act(async () => {
          fireEvent.click(await screen.findByText("Apply Jira"));
        });
        expect(screen.getByText(`jira ${status}`)).toBeTruthy();
        await reopen();
        expect(screen.getByText("jira idle")).toBeTruthy();
      });

      it(`a ${name} that ended while closed shows on the next visit only`, async () => {
        let end: () => void = () => {};
        api.connectJira.mockImplementationOnce(
          () =>
            new Promise<void>((res, rej) => {
              end = () => settle().then(res, rej);
            }),
        );
        api.getBoard.mockResolvedValue(board);
        render(<App />);
        await screen.findByText("board");
        chooseSettings();
        fireEvent.click(await screen.findByText("Apply Jira"));
        fireEvent.click(screen.getByText("Close unchanged"));
        await screen.findByText("board");
        await act(async () => end());
        chooseSettings();
        expect(await screen.findByText(`jira ${status}`)).toBeTruthy();
        await reopen();
        expect(screen.getByText("jira idle")).toBeTruthy();
      });
    }

    it("a check still running when settings close shows when they reopen", async () => {
      api.connectJira.mockReturnValueOnce(new Promise<void>(() => {}));
      api.getBoard.mockResolvedValue(board);
      render(<App />);
      await screen.findByText("board");
      chooseSettings();
      fireEvent.click(await screen.findByText("Apply Jira"));
      await reopen();
      expect(screen.getByText("jira checking")).toBeTruthy();
    });
  });
});
