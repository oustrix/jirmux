import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  getSettings: vi.fn(),
  connectJira: vi.fn(),
}));
vi.mock("../../api", () => api);
type StubProps = {
  settings: { jira_url: string; repo_root: string | null };
  onChanged: (patch: object) => void;
};
const stubs = vi.hoisted(() => ({
  jiraChanged: null as null | ((patch: object) => void),
}));
vi.mock("./JiraSection", () => ({
  default: ({ settings, onChanged }: StubProps) => {
    stubs.jiraChanged = onChanged;
    return (
      <div>
        jira stub {settings.jira_url} <input aria-label="stub input" />
      </div>
    );
  },
}));
vi.mock("./ReposSection", () => ({
  default: ({ settings, onChanged }: StubProps) => (
    <div>
      repos stub {settings.repo_root ?? ""}
      <button type="button" onClick={() => onChanged({ repo_root: "/a" })}>
        stub add
      </button>
    </div>
  ),
}));
vi.mock("./AgentSection", () => ({
  default: () => {
    const [n, setN] = useState(0);
    return (
      <button type="button" onClick={() => setN(n + 1)}>
        agent stub {n}
      </button>
    );
  },
}));
vi.mock("./BitbucketSection", () => ({
  default: () => <div>bitbucket stub</div>,
}));
const activeStub = vi.hoisted(
  () =>
    (name: string) =>
    ({ active }: { active: boolean }) =>
      `${name} stub ${active ? "on" : "off"}`,
);
vi.mock("./AgentsSection", () => ({ default: activeStub("agents") }));
vi.mock("./PipelineSection", () => ({ default: activeStub("pipeline") }));
vi.mock("./BoardSection", () => ({ default: () => <div>board stub</div> }));

import { createJiraStore, type JiraStore } from "../../jiraStore";
import SettingsScreen from "./SettingsScreen";

const updater = {
  version: "0.1.5",
  state: { kind: "idle" as const },
  check: vi.fn(),
  install: vi.fn(),
  restart: vi.fn(),
};

const onClose = vi.fn();
let jira: JiraStore;

beforeEach(() => {
  onClose.mockReset();
  jira = createJiraStore();
  api.connectJira.mockReset().mockResolvedValue(undefined);
  api.getSettings.mockReset().mockResolvedValue({
    jira_url: "",
    repo_root: null,
    has_token: false,
    jira_insecure_tls: false,
    bitbucket_url: "",
    bitbucket_insecure_tls: false,
    agent_env: [],
    status_order: [],
  });
});
afterEach(cleanup);

const open = async () => {
  render(
    <SettingsScreen
      onClose={onClose}
      updater={updater}
      jira={jira}
      start="jira"
    />,
  );
  await screen.findByText(/jira stub/);
};
const search = () => screen.getByLabelText("Search settings");
const item = (name: string) => screen.getByRole("button", { name });
/** Every pane stays mounted; only the current one is not hidden. */
const hidden = (text: string | RegExp) =>
  screen.getByText(text).closest("[hidden]") !== null;

describe("SettingsScreen", () => {
  it("opens Jira first and switches sections", async () => {
    await open();
    expect(hidden(/jira stub/)).toBe(false);
    expect(hidden("repos stub")).toBe(true);
    fireEvent.click(item("Repositories"));
    expect(hidden("repos stub")).toBe(false);
    expect(hidden(/jira stub/)).toBe(true);
  });

  it("lists the sections in order and tells a pane when it is shown", async () => {
    await open();
    const names = screen
      .getAllByRole("button")
      .map((b) => b.querySelector(".st-glyph + span")?.textContent)
      .filter(Boolean);
    expect(names).toEqual([
      "Jira",
      "Bitbucket",
      "Repositories",
      "Claude Code",
      "Agents",
      "Pipeline",
      "Board",
      "About",
    ]);
    expect(screen.getByText("agents stub off")).toBeTruthy();
    fireEvent.click(item("Agents"));
    expect(screen.getByText("agents stub on")).toBeTruthy();
    expect(screen.getByText("pipeline stub off")).toBeTruthy();
    fireEvent.change(search(), { target: { value: "zzz" } });
    expect(screen.getByText("agents stub off")).toBeTruthy();
  });

  it("Back to board and Esc close", async () => {
    await open();
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("reports whether a save touched what the board depends on", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    fireEvent.click(await screen.findByText("stub add"));
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenLastCalledWith(false);
    fireEvent.click(item("Jira"));
    act(() => stubs.jiraChanged?.({ jira_url: "https://new" }));
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenLastCalledWith(true);
  });

  it("Esc in a non-empty search clears it first", async () => {
    await open();
    search().focus();
    fireEvent.change(search(), { target: { value: "cert" } });
    fireEvent.keyDown(search(), { key: "Escape" });
    expect((search() as HTMLInputElement).value).toBe("");
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("Esc in a section input only blurs it", async () => {
    await open();
    const input = screen.getByLabelText("stub input");
    input.focus();
    expect(document.activeElement).toBe(input);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(document.activeElement).not.toBe(input);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("search dims sections without hits and jumps to the first with some", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    expect(hidden("repos stub")).toBe(false);
    fireEvent.change(search(), { target: { value: "cert" } });
    // Only Jira matches: the screen moves there from Repositories.
    await waitFor(() => expect(hidden(/jira stub/)).toBe(false));
    expect(hidden("repos stub")).toBe(true);
    expect(item("Jira").getAttribute("aria-current")).toBe("page");
    expect(item("Repositories").getAttribute("aria-current")).toBeNull();
    expect(item("Claude Code").getAttribute("aria-disabled")).toBe("true");
    expect(item("Jira").getAttribute("aria-disabled")).toBe("false");
  });

  it("Cmd+F focuses search", async () => {
    await open();
    fireEvent.keyDown(window, { key: "f", metaKey: true });
    expect(document.activeElement).toBe(search());
  });

  it("a patch from a hidden section keeps other fields", async () => {
    await open();
    const late = stubs.jiraChanged;
    fireEvent.click(item("Repositories"));
    fireEvent.click(await screen.findByText("stub add"));
    expect(screen.getByText("repos stub /a")).toBeTruthy();
    act(() => late?.({ jira_url: "https://new" }));
    fireEvent.click(item("Jira"));
    expect(await screen.findByText(/jira stub https:\/\/new/)).toBeTruthy();
    fireEvent.click(item("Repositories"));
    expect(screen.getByText("repos stub /a")).toBeTruthy();
  });

  it("Esc on a focused button in the pane only blurs it", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    const btn = await screen.findByText("stub add");
    btn.focus();
    expect(document.activeElement).toBe(btn);
    fireEvent.keyDown(btn, { key: "Escape" });
    expect(document.activeElement).not.toBe(btn);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Esc already handled by a control does not close", async () => {
    await open();
    const stop = (e: KeyboardEvent) => e.preventDefault();
    window.addEventListener("keydown", stop, { capture: true });
    try {
      fireEvent.keyDown(window, { key: "Escape" });
    } finally {
      window.removeEventListener("keydown", stop, { capture: true });
    }
    expect(onClose).not.toHaveBeenCalled();
  });

  it("shows No results for zzz", async () => {
    await open();
    fireEvent.change(search(), { target: { value: "zzz" } });
    expect(screen.getByText("No results")).toBeTruthy();
  });

  const applyJira = (url: string) =>
    jira.apply({ url, token: "", insecure: false, savedUrl: "" });

  it("a Jira save from the store updates the copy and counts for the board", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    // No Jira pane is shown: the store still reaches the screen.
    await act(async () => {
      applyJira("https://new");
    });
    fireEvent.click(item("Jira"));
    expect(screen.getByText(/jira stub https:\/\/new/)).toBeTruthy();
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenLastCalledWith(true);
  });

  it("a reopened screen gets the result of a check from the closed one", async () => {
    let resolve: () => void = () => {};
    api.connectJira.mockReturnValueOnce(
      new Promise<void>((r) => {
        resolve = r;
      }),
    );
    await open();
    act(() => {
      applyJira("https://new");
    });
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenLastCalledWith(false);
    cleanup();
    await open();
    expect(screen.getByText(/jira stub/).textContent).not.toContain("new");
    await act(async () => resolve());
    expect(screen.getByText(/jira stub https:\/\/new/)).toBeTruthy();
  });

  it("a check that finished while the screen loaded is not lost", async () => {
    await act(async () => {
      applyJira("https://new");
    });
    // getSettings answered with what it read before the check persisted.
    await open();
    expect(screen.getByText(/jira stub https:\/\/new/)).toBeTruthy();
  });

  it("switching sections and searching keep each section's state", async () => {
    await open();
    fireEvent.click(item("Claude Code"));
    fireEvent.click(screen.getByText("agent stub 0"));
    fireEvent.click(item("Jira"));
    fireEvent.change(search(), { target: { value: "zzz" } });
    expect(screen.getByText("No results")).toBeTruthy();
    fireEvent.change(search(), { target: { value: "" } });
    fireEvent.click(item("Claude Code"));
    expect(screen.getByText("agent stub 1")).toBeTruthy();
  });
});
