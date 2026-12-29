import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ connectJira: vi.fn(), checkJira: vi.fn() }));
vi.mock("../../api", () => api);

import {
  createJiraStore,
  type JiraStore,
  JiraStoreContext,
} from "../../jiraStore";
import JiraSection from "./JiraSection";

const saved: Settings = {
  jira_url: "https://old",
  repo_root: null,
  has_token: true,
  jira_insecure_tls: false,
  bitbucket_url: "",
  bitbucket_insecure_tls: false,
  agent_env: [],
  status_order: [],
  default_status_order: [],
  pipeline: {
    auto: true,
    tasks: 2,
    architects: 2,
    reviews: 1,
    review_tokens: 15,
  },
};

const onChanged = vi.fn();
let store: JiraStore;

/** Like SettingsScreen: the settings copy follows what the store persisted. */
function Screen({
  initial,
  show = true,
}: {
  initial: Settings;
  show?: boolean;
}) {
  const [settings, setSettings] = useState(initial);
  useEffect(
    () =>
      store.onPersisted((p) => {
        onChanged(p);
        setSettings((s) => ({ ...s, ...p }));
      }),
    [],
  );
  return (
    <JiraStoreContext.Provider value={store}>
      {show && (
        <JiraSection
          settings={settings}
          onChanged={() => {}}
          highlight={new Set()}
        />
      )}
    </JiraStoreContext.Provider>
  );
}

function setup(settings: Settings = saved) {
  return render(<Screen initial={settings} />);
}

const urlInput = () => screen.getByLabelText("Server URL") as HTMLInputElement;

async function changeUrl(v: string) {
  fireEvent.change(urlInput(), { target: { value: v } });
  await act(async () => {
    fireEvent.blur(urlInput());
  });
}

beforeEach(() => {
  api.connectJira.mockReset().mockResolvedValue(undefined);
  api.checkJira.mockReset().mockResolvedValue(undefined);
  onChanged.mockReset();
  store = createJiraStore();
});
afterEach(cleanup);

describe("JiraSection", () => {
  it("applies url on blur with saved token", async () => {
    setup();
    await changeUrl("https://new");
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://new",
      undefined,
      false,
    );
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith({
        jira_url: "https://new",
        jira_insecure_tls: false,
        has_token: true,
      }),
    );
    expect(screen.getByText("Connected")).toBeTruthy();
  });

  it("does not call connectJira when nothing changed", async () => {
    setup();
    await act(async () => {
      fireEvent.blur(urlInput());
    });
    expect(api.connectJira).not.toHaveBeenCalled();
  });

  it("toggle applies immediately with draft url", async () => {
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://draft" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("switch"));
    });
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://draft",
      undefined,
      true,
    );
  });

  it("auth after url change opens token field", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "auth",
      message: "HTTP 401",
    });
    const { container } = setup();
    await changeUrl("https://new");
    expect(
      await screen.findByText(
        "The saved token is for another server. Enter a token for this one.",
      ),
    ).toBeTruthy();
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    expect(document.activeElement).toBe(token);
    expect(container.querySelector(".err-text")).toBeNull();
    fireEvent.change(token, { target: { value: "tok" } });
    await act(async () => {
      fireEvent.blur(token);
    });
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://new",
      "tok",
      false,
    );
  });

  it("failure keeps draft and offers Revert", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "error",
      message: "Jira: HTTP 500",
    });
    setup();
    await changeUrl("https://new");
    expect(await screen.findByText("Jira: HTTP 500")).toBeTruthy();
    expect(urlInput().value).toBe("https://new");
    expect(onChanged).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Revert" }));
    expect(urlInput().value).toBe("https://old");
    expect(screen.queryByText("Jira: HTTP 500")).toBeNull();
  });

  it("tls error offers the toggle", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "tls",
      message: "certificate",
    });
    setup();
    await changeUrl("https://new");
    expect(
      await screen.findByText(/Insecure: the connection to Jira/),
    ).toBeTruthy();
    expect(screen.getByRole("switch")).toBeTruthy();
  });

  it("Test re-checks saved values and saves nothing", async () => {
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://draft" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Test" }));
    });
    expect(api.checkJira).toHaveBeenCalledTimes(1);
    expect(api.connectJira).not.toHaveBeenCalled();
    expect(onChanged).not.toHaveBeenCalled();
    expect(await screen.findByText("Connected")).toBeTruthy();
    expect(urlInput().value).toBe("https://draft");
  });

  it("Test shows the check's error", async () => {
    api.checkJira.mockRejectedValueOnce({ code: "tls", message: "bad cert" });
    setup();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Test" }));
    });
    expect(screen.getByText("bad cert").className).toContain("err-text");
    expect(screen.getByText(/Insecure: the connection to Jira/)).toBeTruthy();
  });

  it("Replace… reveals token field", () => {
    setup();
    expect(screen.queryByLabelText("Token")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Replace…" }));
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    expect(token.placeholder).toBe("Stored in Keychain");
  });

  it("asks for a token locally when none is saved", async () => {
    setup({ ...saved, has_token: false, jira_url: "" });
    await changeUrl("https://new");
    expect(api.connectJira).not.toHaveBeenCalled();
    expect(await screen.findByText("Enter a token (PAT)")).toBeTruthy();
  });

  it("rejects a url without scheme locally", async () => {
    setup();
    await changeUrl("jira.example.com");
    expect(api.connectJira).not.toHaveBeenCalled();
    expect(
      await screen.findByText("Jira URL must start with http:// or https://"),
    ).toBeTruthy();
  });

  it("reports a success that finished after the draft moved on", async () => {
    let resolve: () => void = () => {};
    api.connectJira.mockReturnValueOnce(
      new Promise<void>((r) => {
        resolve = r;
      }),
    );
    setup();
    await changeUrl("https://new");
    expect(
      screen.getByRole("button", { name: "Revert" }).hasAttribute("disabled"),
    ).toBe(true);
    fireEvent.change(urlInput(), { target: { value: "https://newer" } });
    await act(async () => {
      resolve();
    });
    expect(onChanged).toHaveBeenCalledWith(
      expect.objectContaining({ jira_url: "https://new" }),
    );
    expect(urlInput().value).toBe("https://newer");
    expect(screen.queryByText("Connected")).toBeNull();
  });

  it("Test keeps the token draft", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "auth", message: "x" });
    api.checkJira.mockRejectedValueOnce({ code: "auth", message: "x" });
    setup();
    await changeUrl("https://new");
    const token = await screen.findByLabelText("Token");
    fireEvent.change(token, { target: { value: "typed" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Test" }));
    });
    expect((screen.getByLabelText("Token") as HTMLInputElement).value).toBe(
      "typed",
    );
  });

  it("Revert cancels Replace…", () => {
    setup();
    fireEvent.click(screen.getByRole("button", { name: "Replace…" }));
    fireEvent.click(screen.getByRole("button", { name: "Revert" }));
    expect(screen.queryByLabelText("Token")).toBeNull();
  });

  it("editing the url after an auth rejection tries again", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "auth", message: "x" });
    setup();
    await changeUrl("https://new");
    await screen.findByLabelText("Token");
    await changeUrl("https://newer");
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://newer",
      undefined,
      false,
    );
  });

  it("sends only the Jira fields, normalized like the backend", async () => {
    setup();
    await changeUrl("  https://new//  ");
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://new",
      undefined,
      false,
    );
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith({
        jira_url: "https://new",
        jira_insecure_tls: false,
        has_token: true,
      }),
    );
    expect(urlInput().value).toBe("https://new");
  });

  it("runs checks one at a time and the last request wins", async () => {
    const resolvers: (() => void)[] = [];
    api.connectJira.mockImplementation(
      () =>
        new Promise<void>((r) => {
          resolvers.push(r);
        }),
    );
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://a" } });
    fireEvent.keyDown(urlInput(), { key: "Enter" });
    fireEvent.change(urlInput(), { target: { value: "https://b" } });
    fireEvent.keyDown(urlInput(), { key: "Enter" });
    fireEvent.change(urlInput(), { target: { value: "https://c" } });
    fireEvent.keyDown(urlInput(), { key: "Enter" });
    expect(api.connectJira).toHaveBeenCalledTimes(1);
    await act(async () => resolvers[0]());
    // https://b was replaced in the queue by https://c.
    expect(api.connectJira).toHaveBeenCalledTimes(2);
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://c",
      undefined,
      false,
    );
    expect(screen.queryByText("Connected")).toBeNull();
    // The outdated success does not end the newer check's status.
    expect(screen.getByText("Checking…")).toBeTruthy();
    await act(async () => resolvers[1]());
    expect(onChanged.mock.calls.map((c) => c[0].jira_url)).toEqual([
      "https://a",
      "https://c",
    ]);
    expect(screen.getByText("Connected")).toBeTruthy();
  });

  it("a Test outdated by a newer apply does not set the status", async () => {
    let reject: (e: unknown) => void = () => {};
    api.checkJira.mockReturnValueOnce(
      new Promise<void>((_, r) => {
        reject = r;
      }),
    );
    setup();
    fireEvent.click(screen.getByRole("button", { name: "Test" }));
    fireEvent.change(urlInput(), { target: { value: "https://new" } });
    await act(async () => {
      fireEvent.keyDown(urlInput(), { key: "Enter" });
    });
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://new",
      undefined,
      false,
    );
    expect(screen.getByText("Connected")).toBeTruthy();
    await act(async () => reject({ code: "error", message: "old failure" }));
    expect(screen.queryByText("old failure")).toBeNull();
    expect(screen.getByText("Connected")).toBeTruthy();
  });

  it("blur does not re-run a check that failed unchanged", async () => {
    api.connectJira.mockRejectedValue({ code: "error", message: "HTTP 500" });
    setup();
    urlInput().focus();
    fireEvent.change(urlInput(), { target: { value: "https://new" } });
    await act(async () => {
      fireEvent.keyDown(urlInput(), { key: "Enter" });
    });
    expect(await screen.findByText("HTTP 500")).toBeTruthy();
    const revert = screen.getByRole("button", { name: "Revert" });
    // mousedown must not move focus out of the field.
    expect(fireEvent.mouseDown(revert)).toBe(false);
    expect(
      fireEvent.mouseDown(screen.getByRole("button", { name: "Test" })),
    ).toBe(false);
    // Even if the field loses focus, the same failing bundle is not re-run.
    await act(async () => {
      fireEvent.blur(urlInput());
    });
    expect(api.connectJira).toHaveBeenCalledTimes(1);
    fireEvent.click(revert);
    expect(urlInput().value).toBe("https://old");
    expect(api.connectJira).toHaveBeenCalledTimes(1);
  });

  it("Enter retries a check that failed", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "error", message: "x" });
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://new" } });
    await act(async () => {
      fireEvent.keyDown(urlInput(), { key: "Enter" });
    });
    await screen.findByText("x");
    await act(async () => {
      fireEvent.keyDown(urlInput(), { key: "Enter" });
    });
    expect(api.connectJira).toHaveBeenCalledTimes(2);
  });

  it("token placeholder asks for a new token after a rejection", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "auth", message: "x" });
    setup();
    await changeUrl("https://new");
    const token = (await screen.findByLabelText("Token")) as HTMLInputElement;
    expect(token.placeholder).toBe("Enter a new token");
  });

  it("a repeat of the request in flight is not queued again", async () => {
    let resolve: () => void = () => {};
    api.connectJira.mockReturnValueOnce(
      new Promise<void>((r) => {
        resolve = r;
      }),
    );
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://new" } });
    fireEvent.keyDown(urlInput(), { key: "Enter" });
    await act(async () => {
      fireEvent.blur(urlInput());
    });
    fireEvent.keyDown(urlInput(), { key: "Enter" });
    await act(async () => resolve());
    expect(api.connectJira).toHaveBeenCalledTimes(1);
    expect(screen.getByText("Connected")).toBeTruthy();
  });

  it("a token typed while checking is kept", async () => {
    let resolve: () => void = () => {};
    api.connectJira.mockReturnValueOnce(
      new Promise<void>((r) => {
        resolve = r;
      }),
    );
    setup();
    fireEvent.click(screen.getByRole("button", { name: "Replace…" }));
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    fireEvent.change(token, { target: { value: "first" } });
    fireEvent.keyDown(token, { key: "Enter" });
    expect(api.connectJira).toHaveBeenCalledWith("https://old", "first", false);
    fireEvent.change(token, { target: { value: "second" } });
    await act(async () => resolve());
    expect((screen.getByLabelText("Token") as HTMLInputElement).value).toBe(
      "second",
    );
    expect(screen.queryByText("Connected")).toBeNull();
  });

  it("editing after Connected resets the status", async () => {
    setup();
    await changeUrl("https://new");
    expect(screen.getByText("Connected")).toBeTruthy();
    fireEvent.change(urlInput(), { target: { value: "https://newer" } });
    expect(screen.queryByText("Connected")).toBeNull();
  });

  it("toggling back to a bundle that failed re-runs the check", async () => {
    api.connectJira.mockRejectedValue({ code: "error", message: "HTTP 500" });
    setup();
    const toggle = () =>
      act(async () => {
        fireEvent.click(screen.getByRole("switch"));
      });
    await toggle();
    expect(await screen.findByText("HTTP 500")).toBeTruthy();
    // Off matches the saved values: nothing to send.
    await toggle();
    expect(api.connectJira).toHaveBeenCalledTimes(1);
    // On again is exactly the bundle that failed: a toggle still re-runs it.
    await toggle();
    expect(api.connectJira).toHaveBeenCalledTimes(2);
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://old",
      undefined,
      true,
    );
  });

  // Closing and reopening settings mounts a new section on the same store
  // (App ends the visit in between) while a check started by the old one may
  // still run.
  const close = (r: ReturnType<typeof setup>) => {
    r.rerender(<Screen initial={saved} show={false} />);
    act(() => store.endVisit());
  };
  const show = (r: ReturnType<typeof setup>) =>
    r.rerender(<Screen initial={saved} show />);
  const reopen = (r: ReturnType<typeof setup>) => {
    close(r);
    show(r);
  };
  const pendingConnect = () => {
    const p: { resolve: () => void; reject: (e: unknown) => void } = {
      resolve: () => {},
      reject: () => {},
    };
    api.connectJira.mockReturnValueOnce(
      new Promise<void>((res, rej) => {
        p.resolve = res;
        p.reject = rej;
      }),
    );
    return p;
  };

  describe("survives closing and reopening settings", () => {
    it("shows the check in flight, then its result, and a blur keeps it", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://new");
      reopen(r);
      expect(screen.getByText("Checking…")).toBeTruthy();
      expect(urlInput().value).toBe("https://new");
      await act(async () => job.resolve());
      expect(screen.getByText("Connected")).toBeTruthy();
      expect(urlInput().value).toBe("https://new");
      expect(screen.queryByRole("button", { name: "Revert" })).toBeNull();
      // The bug: a stale draft resubmitted the old URL on the next blur.
      await act(async () => {
        fireEvent.blur(urlInput());
      });
      expect(api.connectJira).toHaveBeenCalledTimes(1);
    });

    it("queues an edit made after reopening behind the check in flight", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://a");
      reopen(r);
      await changeUrl("https://b");
      expect(api.connectJira).toHaveBeenCalledTimes(1);
      await act(async () => job.resolve());
      expect(api.connectJira).toHaveBeenCalledTimes(2);
      expect(api.connectJira).toHaveBeenLastCalledWith(
        "https://b",
        undefined,
        false,
      );
      await waitFor(() => expect(screen.getByText("Connected")).toBeTruthy());
      expect(onChanged.mock.calls.map((c) => c[0].jira_url)).toEqual([
        "https://a",
        "https://b",
      ]);
      expect(urlInput().value).toBe("https://b");
    });

    it("a superseded success does not end the newer check's status", async () => {
      const a = pendingConnect();
      const b = pendingConnect();
      const r = setup();
      fireEvent.change(urlInput(), { target: { value: "https://a" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      fireEvent.change(urlInput(), { target: { value: "https://b" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      reopen(r);
      expect(urlInput().value).toBe("https://b");
      await act(async () => a.resolve());
      expect(screen.getByText("Checking…")).toBeTruthy();
      expect(urlInput().value).toBe("https://b");
      await act(async () => b.resolve());
      expect(screen.getByText("Connected")).toBeTruthy();
      expect(onChanged.mock.calls.map((c) => c[0].jira_url)).toEqual([
        "https://a",
        "https://b",
      ]);
    });

    it("shows a failure that arrived meanwhile, with the failed draft", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://new");
      close(r);
      await act(async () => job.reject({ code: "error", message: "HTTP 500" }));
      show(r);
      expect(screen.getByText("HTTP 500").className).toContain("err-text");
      expect(urlInput().value).toBe("https://new");
      // Unchanged failed bundle: a blur does not re-run it.
      await act(async () => {
        fireEvent.blur(urlInput());
      });
      expect(api.connectJira).toHaveBeenCalledTimes(1);
      fireEvent.click(screen.getByRole("button", { name: "Revert" }));
      expect(urlInput().value).toBe("https://old");
      expect(screen.queryByText("HTTP 500")).toBeNull();
      expect(onChanged).not.toHaveBeenCalled();
    });

    it("an auth rejection asks for a token after reopening", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://new");
      reopen(r);
      await act(async () => job.reject({ code: "auth", message: "HTTP 401" }));
      expect(
        screen.getByText(
          "The saved token is for another server. Enter a token for this one.",
        ),
      ).toBeTruthy();
      const token = screen.getByLabelText("Token") as HTMLInputElement;
      expect(document.activeElement).toBe(token);
      fireEvent.change(token, { target: { value: "tok" } });
      await act(async () => {
        fireEvent.blur(token);
      });
      expect(api.connectJira).toHaveBeenLastCalledWith(
        "https://new",
        "tok",
        false,
      );
    });

    it("a TLS failure offers the toggle after reopening", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://new");
      reopen(r);
      await act(async () => job.reject({ code: "tls", message: "bad cert" }));
      expect(screen.getByText("bad cert")).toBeTruthy();
      expect(screen.getByText(/Insecure: the connection to Jira/)).toBeTruthy();
    });

    it("shows the result of a Test started before closing", async () => {
      let resolve: () => void = () => {};
      api.checkJira.mockReturnValueOnce(
        new Promise<void>((r) => {
          resolve = r;
        }),
      );
      const r = setup();
      fireEvent.click(screen.getByRole("button", { name: "Test" }));
      reopen(r);
      expect(screen.getByText("Checking…")).toBeTruthy();
      await act(async () => resolve());
      expect(screen.getByText("Connected")).toBeTruthy();
      expect(api.connectJira).not.toHaveBeenCalled();
    });
  });

  describe("a finished check's outcome lasts one visit", () => {
    const AUTH =
      "The saved token is for another server. Enter a token for this one.";
    const TLS = /Insecure: the connection to Jira/;
    type Outcome = {
      settle: (job: ReturnType<typeof pendingConnect>) => void;
      shown: string | RegExp;
      /** URL the field shows once the outcome is forgotten. */
      after: string;
    };
    const outcomes: Record<string, Outcome> = {
      ok: {
        settle: (j) => j.resolve(),
        shown: "Connected",
        after: "https://new",
      },
      error: {
        settle: (j) => j.reject({ code: "error", message: "HTTP 500" }),
        shown: "HTTP 500",
        after: "https://old",
      },
      auth: {
        settle: (j) => j.reject({ code: "auth", message: "HTTP 401" }),
        shown: AUTH,
        after: "https://old",
      },
      tls: {
        settle: (j) => j.reject({ code: "tls", message: "bad cert" }),
        shown: TLS,
        after: "https://old",
      },
    };
    const expectForgotten = (o: Outcome) => {
      expect(screen.queryByText(o.shown)).toBeNull();
      expect(screen.queryByText("Checking…")).toBeNull();
      expect(screen.queryByText(AUTH)).toBeNull();
      expect(screen.queryByText(TLS)).toBeNull();
      expect(screen.queryByLabelText("Token")).toBeNull();
      expect(urlInput().value).toBe(o.after);
    };

    for (const [name, o] of Object.entries(outcomes)) {
      it(`${name} seen, then settings reopened: gone`, async () => {
        const job = pendingConnect();
        const r = setup();
        await changeUrl("https://new");
        await act(async () => o.settle(job));
        expect(screen.getByText(o.shown)).toBeTruthy();
        reopen(r);
        expectForgotten(o);
      });

      it(`${name} ended while settings were closed: shown on the next visit only`, async () => {
        const job = pendingConnect();
        const r = setup();
        await changeUrl("https://new");
        close(r);
        await act(async () => o.settle(job));
        show(r);
        expect(screen.getByText(o.shown)).toBeTruthy();
        reopen(r);
        expectForgotten(o);
      });

      if (name !== "ok") {
        it(`${name}: Revert drops it`, async () => {
          const job = pendingConnect();
          setup();
          await changeUrl("https://new");
          await act(async () => o.settle(job));
          fireEvent.click(screen.getByRole("button", { name: "Revert" }));
          expectForgotten(o);
        });
      }
    }

    it("ok: Revert is not offered, nothing to revert", async () => {
      setup();
      await changeUrl("https://new");
      expect(screen.getByText("Connected")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Revert" })).toBeNull();
    });

    it("superseded: the newer request's outcome is the one kept, for one visit", async () => {
      const a = pendingConnect();
      const b = pendingConnect();
      const r = setup();
      fireEvent.change(urlInput(), { target: { value: "https://a" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      fireEvent.change(urlInput(), { target: { value: "https://b" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      close(r);
      await act(async () => a.resolve());
      await act(async () => b.reject({ code: "error", message: "HTTP 500" }));
      show(r);
      expect(screen.getByText("HTTP 500")).toBeTruthy();
      expect(urlInput().value).toBe("https://b");
      reopen(r);
      expect(screen.queryByText("HTTP 500")).toBeNull();
      // What the superseded success persisted.
      expect(urlInput().value).toBe("https://a");
    });

    it("superseded while open: forgotten on reopen, the persisted URL stays", async () => {
      const a = pendingConnect();
      const b = pendingConnect();
      const r = setup();
      fireEvent.change(urlInput(), { target: { value: "https://a" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      fireEvent.change(urlInput(), { target: { value: "https://b" } });
      fireEvent.keyDown(urlInput(), { key: "Enter" });
      await act(async () => a.resolve());
      expect(screen.getByText("Checking…")).toBeTruthy();
      await act(async () => b.resolve());
      expect(screen.getByText("Connected")).toBeTruthy();
      reopen(r);
      expect(screen.queryByText("Connected")).toBeNull();
      expect(urlInput().value).toBe("https://b");
    });

    it("a check still running at close keeps Checking… and its draft", async () => {
      const job = pendingConnect();
      const r = setup();
      await changeUrl("https://new");
      reopen(r);
      expect(screen.getByText("Checking…")).toBeTruthy();
      expect(urlInput().value).toBe("https://new");
      // A second close while it still runs keeps it as well.
      reopen(r);
      expect(screen.getByText("Checking…")).toBeTruthy();
      await act(async () => job.resolve());
      expect(screen.getByText("Connected")).toBeTruthy();
    });

    for (const [how, leave] of [
      [
        "Revert",
        (_r: ReturnType<typeof setup>) => {
          fireEvent.click(screen.getByRole("button", { name: "Revert" }));
        },
      ],
      ["reopening settings", reopen],
    ] as const) {
      it(`a failed URL retyped after ${how} is checked again on blur`, async () => {
        api.connectJira.mockRejectedValueOnce({ code: "error", message: "x" });
        const r = setup();
        await changeUrl("https://new");
        expect(screen.getByText("x")).toBeTruthy();
        leave(r);
        expect(urlInput().value).toBe("https://old");
        await changeUrl("https://new");
        expect(api.connectJira).toHaveBeenCalledTimes(2);
        expect(screen.getByText("Connected")).toBeTruthy();
      });
    }

    it("a failed Test does not make blur skip an earlier failed bundle", async () => {
      api.connectJira.mockRejectedValueOnce({ code: "error", message: "x" });
      api.checkJira.mockRejectedValueOnce({ code: "error", message: "y" });
      setup();
      await changeUrl("https://new");
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Test" }));
      });
      expect(screen.getByText("y")).toBeTruthy();
      await act(async () => {
        fireEvent.blur(urlInput());
      });
      expect(api.connectJira).toHaveBeenCalledTimes(2);
    });

    it("a failure no longer shown does not swallow a blur", async () => {
      api.connectJira.mockRejectedValueOnce({ code: "error", message: "x" });
      setup();
      await changeUrl("https://new");
      expect(screen.getByText("x")).toBeTruthy();
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Test" }));
      });
      expect(screen.getByText("Connected")).toBeTruthy();
      await act(async () => {
        fireEvent.blur(urlInput());
      });
      expect(api.connectJira).toHaveBeenCalledTimes(2);
    });
  });

  describe("a failed apply that carried a token", () => {
    const fail = async () => {
      fireEvent.click(screen.getByRole("button", { name: "Replace…" }));
      fireEvent.change(urlInput(), { target: { value: "https://new" } });
      const token = screen.getByLabelText("Token");
      fireEvent.change(token, { target: { value: "t1" } });
      await act(async () => {
        fireEvent.keyDown(token, { key: "Enter" });
      });
    };

    it("keeps the whole draft in the form that sent it", async () => {
      api.connectJira.mockRejectedValueOnce({ code: "error", message: "x" });
      setup();
      await fail();
      expect(screen.getByText("x")).toBeTruthy();
      expect(urlInput().value).toBe("https://new");
      expect((screen.getByLabelText("Token") as HTMLInputElement).value).toBe(
        "t1",
      );
    });

    it("is not restored without its token in a reopened form", async () => {
      const job = pendingConnect();
      const r = setup();
      await fail();
      close(r);
      await act(async () => job.reject({ code: "error", message: "x" }));
      show(r);
      expect(screen.getByText("x")).toBeTruthy();
      // The URL alone with the saved token is not what the user sent.
      expect(urlInput().value).toBe("https://old");
      await act(async () => {
        fireEvent.blur(urlInput());
        fireEvent.keyDown(urlInput(), { key: "Enter" });
      });
      expect(api.connectJira).toHaveBeenCalledTimes(1);
    });
  });

  describe("a local validation error", () => {
    it("goes once the draft changes, even if the apply is a repeat", async () => {
      const job = pendingConnect();
      setup();
      await changeUrl("https://new");
      await changeUrl("no-scheme");
      expect(screen.getByText(/must start with http/)).toBeTruthy();
      // Same as the request in flight: not queued again.
      await changeUrl("https://new");
      expect(api.connectJira).toHaveBeenCalledTimes(1);
      expect(screen.queryByText(/must start with http/)).toBeNull();
      expect(screen.getByText("Checking…")).toBeTruthy();
      await act(async () => job.resolve());
      expect(screen.queryByText(/must start with http/)).toBeNull();
      expect(urlInput().value).toBe("https://new");
    });

    it("stays while the rejected draft is on screen", async () => {
      const job = pendingConnect();
      setup();
      await changeUrl("https://new");
      await changeUrl("no-scheme");
      await act(async () => job.resolve());
      expect(urlInput().value).toBe("no-scheme");
      expect(screen.getByText(/must start with http/)).toBeTruthy();
    });

    it("goes when the field is edited", async () => {
      setup();
      await changeUrl("no-scheme");
      expect(screen.getByText(/must start with http/)).toBeTruthy();
      fireEvent.change(urlInput(), { target: { value: "https://ne" } });
      expect(screen.queryByText(/must start with http/)).toBeNull();
    });
  });
});
