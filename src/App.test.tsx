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
  getInbox: vi.fn(),
  connectJira: vi.fn(),
  activeChats: vi.fn(),
  onOpenChat: vi.fn(),
  onSessionsChanged: vi.fn(),
  busyChats: vi.fn(),
  quitApp: vi.fn(),
  onChatUpdate: vi.fn(),
  onQuitRequested: vi.fn(),
  pipelines: vi.fn(),
  onPipelineChanged: vi.fn(),
  onOpenSettings: async (cb: () => void) => {
    menu.openSettings = cb;
    return () => {};
  },
}));
const restart = vi.hoisted(() => vi.fn());
vi.mock("./api", () => api);
vi.mock("./useAnalysisStates", () => ({ useAnalysisStates: () => ({}) }));
vi.mock("./useSessionSummaries", () => ({ useSessionSummaries: () => ({}) }));
vi.mock("./useUpdater", () => ({ useUpdater: () => ({ restart }) }));
vi.mock("./components/Board", () => ({
  default: ({
    error,
    offBoard,
    updater,
    onView,
    onSelect,
    pipelines,
  }: {
    pipelines: Map<string, unknown>;
    error: string | null;
    offBoard: { issue: { key: string }; state: string; line: string }[];
    updater: { restart: () => void };
    onView: (v: string) => void;
    onSelect: (i: { key: string }) => void;
  }) => (
    <div>
      <button type="button" onClick={() => onSelect({ key: "A-1" })}>
        Open from board
      </button>
      board{error && <span> error: {error}</span>}
      <i>on cards: {[...pipelines.keys()].join(" ")}</i>
      {offBoard.map((t) => (
        <button
          type="button"
          key={t.issue.key}
          onClick={() => onSelect(t.issue)}
        >
          off {t.issue.key} {t.state} <small>{t.line}</small>
        </button>
      ))}
      <button type="button" onClick={updater.restart}>
        Restart
      </button>
      <button type="button" onClick={() => onView("planning")}>
        To planning
      </button>
    </div>
  ),
}));
vi.mock("./components/InboxView", async () => {
  const { useContext } = await vi.importActual<typeof import("react")>("react");
  const { Waiting } = await vi.importActual<
    typeof import("./components/TopBar")
  >("./components/TopBar");
  return {
    default: ({
      active,
      inbox,
      onView,
      onOpenTask,
    }: {
      active: boolean;
      inbox: { rows: { issue: { key: string } }[] };
      onView: (v: string) => void;
      onOpenTask: (i: unknown, to: string, chat: string | null) => void;
    }) => (
      <div>
        inbox{active && <span> on screen</span>} {useContext(Waiting)} waiting
        <button type="button" onClick={() => onView("board")}>
          Leave the inbox
        </button>
        {inbox.rows.flatMap(({ issue }) =>
          (["pipeline", "diff", "pulls", "chats"] as const).map((to) => (
            <button
              type="button"
              key={issue.key + to}
              onClick={() =>
                onOpenTask(issue, to, to === "chats" ? "c1" : null)
              }
            >
              {issue.key} at {to}
            </button>
          )),
        )}
      </div>
    ),
  };
});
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
vi.mock("./components/TaskView", async () => {
  const { useKept } =
    await vi.importActual<typeof import("./useKept")>("./useKept");
  const { useContext, useEffect, useState } =
    await vi.importActual<typeof import("react")>("react");
  const { ChatSwitch } = await vi.importActual<
    typeof import("./components/ChatSwitcher")
  >("./components/ChatSwitcher");
  return {
    default: ({
      issue,
      jump,
      jumpTo,
      needsYou,
      onBack,
    }: {
      issue: { key: string };
      jump: number;
      jumpTo: string;
      needsYou: boolean;
      onBack: () => void;
    }) => {
      // As the real one: it follows a jump, and the user may move on.
      const [tab, setTab] = useState("description");
      useEffect(() => {
        if (jump > 0) setTab(jumpTo);
      }, [jump, jumpTo]);
      const { pipelines, openPipeline } = useContext(ChatSwitch);
      const [open] = useKept<string | null>(`open/${issue.key}`, null);
      return (
        <>
          <button type="button" onClick={onBack}>
            Back
          </button>
          {tab === "chats" && ` ${issue.key} chat ${open}`}
          {["pipeline", "diff", "pulls"].includes(tab) &&
            ` ${issue.key} ${tab}`}
          {needsYou && " (dot)"}
          {pipelines.map((p) => (
            <button
              type="button"
              key={p.issue.key}
              onClick={() => openPipeline(p.issue)}
            >
              row {p.issue.key}
            </button>
          ))}
          <button type="button" onClick={() => setTab("description")}>
            Other tab
          </button>
        </>
      );
    },
  };
});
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
import { active, pipeline } from "./chat.fixture";
import type { JiraStore } from "./jiraStore";
import { stubScrolling, swipeTo } from "./pager.fixture";
import { forgetKept } from "./useKept";

const board = { issues: [], columns: [] };
const notConfigured = { code: "not_configured", message: "not configured" };
/** The text of the page on screen. */
const onScreen = () =>
  document.querySelector(".page:not([inert])")?.textContent ?? "";
/** "Settings…" chosen in the app menu, by a click or Cmd+,. */
/** The app starts on the Inbox. */
const toBoard = async () =>
  fireEvent.click(await screen.findByText("Leave the inbox"));
const chooseSettings = () => act(() => menu.openSettings());

// Braces matter: a function returned from beforeEach runs as its teardown.
beforeEach(() => {
  stubScrolling();
  // jsdom has no modal dialogs.
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  api.getBoard.mockReset();
  api.getInbox
    .mockReset()
    .mockResolvedValue({ rows: [], working: 0, queued: 0 });
  api.connectJira.mockReset();
  restart.mockReset();
  forgetKept();
  api.activeChats.mockReset().mockResolvedValue([]);
  api.onOpenChat.mockReset().mockResolvedValue(() => {});
  api.onSessionsChanged.mockReset().mockResolvedValue(() => {});
  api.busyChats.mockReset().mockResolvedValue(0);
  api.quitApp.mockReset().mockResolvedValue(undefined);
  api.onChatUpdate.mockReset().mockResolvedValue(() => {});
  api.onQuitRequested.mockReset().mockResolvedValue(() => {});
  api.pipelines.mockReset().mockResolvedValue([]);
  api.onPipelineChanged.mockReset().mockResolvedValue(() => {});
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
    /** By pages from the board, which is right of the Inbox. */
    const swipe = (pages: number) =>
      act(() =>
        swipeTo(document.querySelector(".pager") as HTMLElement, pages + 1),
      );
    const start = async () => {
      api.getBoard.mockResolvedValue(withTask);
      render(<App />);
      await toBoard();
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
      expect(onScreen()).toBe("BackOther tab");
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
      expect(onScreen()).toBe("BackOther tab");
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
      expect(onScreen()).toBe("BackOther tab");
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
      await toBoard();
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

describe("tasks with a live chat", () => {
  const live = (state = "working") => [{ issue: { key: "A-1" }, state }];
  const leaveSprint = async () => {
    api.getBoard.mockResolvedValue(board);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_500);
    });
  };
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("an open one stays after it left the sprint, until it is closed", async () => {
    let emit: (u: unknown) => void = () => {};
    api.onChatUpdate.mockImplementation(async (cb) => {
      emit = cb;
      return () => {};
    });
    api.activeChats.mockResolvedValue(live());
    api.getBoard.mockResolvedValue({ issues: [{ key: "A-1" }], columns: [] });
    render(<App />);
    await toBoard();
    fireEvent.click(await screen.findByText("Open from board"));
    await leaveSprint();
    expect(onScreen()).toBe("BackOther tab");
    // The chat ends: the answer can still be read.
    api.activeChats.mockResolvedValue([]);
    await act(async () => emit({ id: "c", meta: { state: "finished" } }));
    expect(onScreen()).toBe("BackOther tab");
    fireEvent.click(screen.getByText("Back"));
    expect(onScreen()).toContain("board");
    expect(screen.queryByText("Back")).toBeNull();
  });

  it("the board lists those that are not on it", async () => {
    api.activeChats.mockResolvedValue([
      ...live("needs_you"),
      { issue: { key: "A-2" }, state: "working" },
    ]);
    api.getBoard.mockResolvedValue({ issues: [{ key: "A-2" }], columns: [] });
    render(<App />);
    fireEvent.click(await screen.findByText("off A-1 needs_you"));
    expect(onScreen()).toBe("BackOther tab");
    expect(screen.queryByText(/off A-2/)).toBeNull();
  });

  it("the board lists a working one beside an unseen end, once", async () => {
    api.activeChats.mockResolvedValue([
      ...live("failed"),
      ...live("working"),
      ...live("working"),
    ]);
    api.getBoard.mockResolvedValue({ issues: [], columns: [] });
    render(<App />);
    expect(await screen.findAllByText(/^off A-1/)).toHaveLength(1);
    screen.getByText("off A-1 working");
  });
});

describe("opening a chat from a notification", () => {
  const start = async (issues: { key: string }[]) => {
    let click: (c: unknown) => void = () => {};
    api.onOpenChat.mockImplementation(async (cb) => {
      click = cb;
      return () => {};
    });
    api.getBoard.mockResolvedValue({ issues, columns: [] });
    render(<App />);
    await screen.findByText("board");
    return (id: string | null, key: string) =>
      act(() => click({ id, issue: { ...active(key).issue, key } }));
  };

  it("goes from one task to another, and back to the first view", async () => {
    const click = await start([{ key: "A-1" }, { key: "A-2" }]);
    fireEvent.click(screen.getByText("To planning"));
    click("c1", "A-1");
    expect(onScreen()).toBe("Back A-1 chat c1Other tab");
    click("c2", "A-2");
    expect(onScreen()).toBe("Back A-2 chat c2Other tab");
    fireEvent.click(screen.getByText("Back"));
    expect(onScreen()).toMatch(/^planning/);
  });

  it("works for a task that left the sprint", async () => {
    const click = await start([]);
    click("c1", "A-9");
    expect(onScreen()).toBe("Back A-9 chat c1Other tab");
  });

  it("opens the task when it is about no chat", async () => {
    const click = await start([{ key: "A-1" }]);
    click("c1", "A-1");
    click(null, "A-1");
    expect(onScreen()).toBe("Back A-1 pipelineOther tab");
  });

  it("shows the Pipeline tab for no chat and Chats for one", async () => {
    const click = await start([{ key: "A-1" }]);
    click(null, "A-1");
    expect(onScreen()).toBe("Back A-1 pipelineOther tab");
    click("c1", "A-1");
    expect(onScreen()).toBe("Back A-1 chat c1Other tab");
  });

  it("closes settings", async () => {
    const click = await start([{ key: "A-1" }]);
    chooseSettings();
    await screen.findByText("Settings screen");
    click("c1", "A-1");
    expect(onScreen()).toBe("Back A-1 chat c1Other tab");
  });
});

describe("pipelines", () => {
  const at = (key: string, over = {}) => pipeline(key, over);

  it("are loaded once and mark the open task that needs the user", async () => {
    api.pipelines.mockResolvedValue([at("A-1", { state: "needs_you" })]);
    api.getBoard.mockResolvedValue({ issues: [{ key: "A-1" }], columns: [] });
    render(<App />);
    fireEvent.click(await screen.findByText("Open from board"));
    await waitFor(() => expect(onScreen()).toContain("(dot)"));
    expect(api.pipelines).toHaveBeenCalledTimes(1);
  });

  it("a row of the open task switches its tab, every time", async () => {
    api.pipelines.mockResolvedValue([at("A-1")]);
    api.getBoard.mockResolvedValue({ issues: [{ key: "A-1" }], columns: [] });
    render(<App />);
    fireEvent.click(await screen.findByText("Open from board"));
    fireEvent.click(await screen.findByText("row A-1"));
    expect(onScreen()).toContain("A-1 pipeline");
    fireEvent.click(screen.getByText("Other tab"));
    expect(onScreen()).not.toContain("A-1 pipeline");
    fireEvent.click(screen.getByText("row A-1"));
    expect(onScreen()).toContain("A-1 pipeline");
  });

  it("those off the board are listed there, and the task opens", async () => {
    api.pipelines.mockResolvedValue([
      at("A-1", { state: "not_running", label: "interrupted" }),
      at("A-2"),
    ]);
    api.getBoard.mockResolvedValue({ issues: [{ key: "A-2" }], columns: [] });
    render(<App />);
    const off = await screen.findByText("interrupted");
    expect(screen.getAllByText(/^off /)).toHaveLength(1);
    // It has no chat: the pipeline alone tells which task this is.
    fireEvent.click(off);
    expect(onScreen()).toBe("Backrow A-1row A-2Other tab");
  });

  it("a chat that needs the user is told there before a working pipeline", async () => {
    api.pipelines.mockResolvedValue([at("A-1")]);
    api.activeChats.mockResolvedValue([
      { issue: { key: "A-1" }, state: "needs_you", asks: "permission" },
    ]);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    expect(await screen.findByText("needs you: permission")).toBeTruthy();
    expect(screen.getAllByText(/^off /)).toHaveLength(1);
  });

  it("one that ended and was looked at is only on its card", async () => {
    api.pipelines.mockResolvedValue([
      at("A-1", { state: "finished", label: "ready", shown: false }),
      at("A-2"),
    ]);
    const issues = [{ key: "A-1" }, { key: "A-2" }];
    api.getBoard.mockResolvedValue({ issues, columns: [] });
    render(<App />);
    expect(await screen.findByText("on cards: A-1 A-2")).toBeTruthy();
    fireEvent.click(screen.getByText("Open from board"));
    expect(await screen.findByText("row A-2")).toBeTruthy();
    expect(screen.queryByText("row A-1")).toBeNull();
    expect(screen.queryByText(/^off /)).toBeNull();
  });

  it("a chat at work is told there before a pipeline that stands", async () => {
    api.pipelines.mockResolvedValue([
      at("A-1", { state: "not_running", label: "paused" }),
    ]);
    api.activeChats.mockResolvedValue([
      { issue: { key: "A-1" }, state: "working", asks: null },
    ]);
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    expect(await screen.findByText("working")).toBeTruthy();
    expect(screen.queryByText("paused")).toBeNull();
    expect(screen.getAllByText(/^off /)).toHaveLength(1);
  });
});

describe("quitting with chats at work", () => {
  const start = async () => {
    let ask: (busy: number) => void = () => {};
    api.onQuitRequested.mockImplementation(async (cb) => {
      ask = cb;
      return () => {};
    });
    api.getBoard.mockResolvedValue(board);
    render(<App />);
    await screen.findByText("Restart");
    return (busy: number) => act(() => ask(busy));
  };

  it("asks, and quits only when told to", async () => {
    const ask = await start();
    ask(2);
    expect(screen.getByRole("dialog").textContent).toContain(
      "2 chats not finished.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Keep working" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.quitApp).not.toHaveBeenCalled();
    ask(1);
    expect(screen.getByRole("dialog").textContent).toContain("1 chat not");
    fireEvent.click(screen.getByRole("button", { name: "Quit anyway" }));
    expect(api.quitApp).toHaveBeenCalledTimes(1);
  });

  it("also over settings", async () => {
    const ask = await start();
    chooseSettings();
    await screen.findByText("Settings screen");
    ask(1);
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("a restart after an update asks as well", async () => {
    await start();
    fireEvent.click(screen.getByText("Restart"));
    await waitFor(() => expect(restart).toHaveBeenCalledTimes(1));
    api.busyChats.mockResolvedValue(1);
    fireEvent.click(screen.getByText("Restart"));
    fireEvent.click(
      await screen.findByRole("button", { name: "Restart anyway" }),
    );
    expect(restart).toHaveBeenCalledTimes(2);
    expect(api.quitApp).not.toHaveBeenCalled();
  });
});

describe("the Inbox", () => {
  const row = (key: string, kind = "pipeline") => ({ issue: { key }, kind });
  const start = async (keys: string[] = ["A-1"]) => {
    const rows = [row("A-1"), row("A-2", "chat"), row("A-3", "ready")];
    api.getInbox.mockResolvedValue({ rows, working: 0, queued: 0 });
    const issues = keys.map((key) => ({ key }));
    api.getBoard.mockResolvedValue({ issues, columns: [] });
    render(<App />);
    await screen.findByText("A-1 at pipeline");
  };
  const swipe = (pages: number) =>
    act(() => swipeTo(document.querySelector(".pager") as HTMLElement, pages));

  it("is where the app starts, and tells how many hold work", async () => {
    await start();
    expect(onScreen()).toMatch(/^inbox on screen 2 waiting/);
    swipe(1);
    expect(onScreen()).toContain("board");
    expect(screen.queryByText("on screen")).toBeNull();
    swipe(2);
    expect(onScreen()).toMatch(/^planning/);
  });

  it("comes back after a task that was opened from it", async () => {
    await start();
    fireEvent.click(screen.getByText("A-1 at pipeline"));
    expect(onScreen()).toBe("Back A-1 pipelineOther tab");
    // The task lies right beside it.
    swipe(0);
    expect(onScreen()).toMatch(/^inbox/);
    expect(screen.queryByText("Back")).toBeNull();
    fireEvent.click(screen.getByText("A-1 at chats"));
    expect(onScreen()).toBe("Back A-1 chat c1Other tab");
    fireEvent.click(screen.getByText("Back"));
    expect(onScreen()).toMatch(/^inbox/);
  });

  it("opens a task at its diff and its pull requests, on the board or not", async () => {
    await start([]);
    fireEvent.click(screen.getByText("A-3 at diff"));
    expect(onScreen()).toBe("Back A-3 diffOther tab");
    fireEvent.click(screen.getByText("Back"));
    fireEvent.click(screen.getByText("A-3 at pulls"));
    expect(onScreen()).toBe("Back A-3 pullsOther tab");
  });

  it("is read again when a pipeline changed", async () => {
    let changed = () => {};
    api.onPipelineChanged.mockImplementation(async (cb) => {
      const before = changed;
      changed = () => {
        before();
        cb("A-1");
      };
      return () => {};
    });
    await start();
    api.getInbox.mockResolvedValue({ rows: [], working: 1, queued: 0 });
    await act(async () => changed());
    expect(onScreen()).toMatch(/^inbox on screen 0 waiting/);
  });
});
