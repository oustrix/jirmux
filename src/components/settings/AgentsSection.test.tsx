import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent, AgentEntry } from "../../api";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({
  listAgents: vi.fn(),
  saveAgent: vi.fn(),
  createAgent: vi.fn(),
  resetAgent: vi.fn(),
  deleteAgent: vi.fn(),
  listSkills: vi.fn(),
  agentFixedText: vi.fn(),
  getClaudeInfo: vi.fn(),
  onClaudeInfoChanged: vi.fn(),
}));
vi.mock("../../api", () => api);
const dialog = vi.hoisted(() => ({
  confirmResetAgent: vi.fn(),
  confirmDeleteAgent: vi.fn(),
}));
vi.mock("../../dialog", () => dialog);

import { forgetKept } from "../../useKept";
import AgentsSection from "./AgentsSection";

const agent = (id: string, over: Partial<Agent> = {}): Agent => ({
  id,
  name: id[0].toUpperCase() + id.slice(1),
  prompt: `Be the ${id}.`,
  model: { model: null, effort: null },
  access: "read",
  skills: [],
  commands: [],
  mcp: [],
  ...over,
});
const entry = (a: Agent, over: Partial<AgentEntry> = {}): AgentEntry => ({
  agent: a,
  builtin: false,
  changed: false,
  error: null,
  ...over,
});

const ARCHITECT = agent("architect", {
  model: { model: "opus", effort: "high" },
  mcp: ["codebase_memory", "jira"],
});
const IMPLEMENTER = agent("implementer", { access: "edit" });

/** What the files hold. */
let files: AgentEntry[];

const put = (a: Agent) => {
  files = files.map((e) =>
    e.agent.id === a.id ? { ...e, agent: a, changed: e.builtin } : e,
  );
};

/** As the backend: only over what the file holds. */
const save = async (a: Agent, was: Agent) => {
  const now = files.find((e) => e.agent.id === a.id);
  if (!now || now.error || JSON.stringify(now.agent) !== JSON.stringify(was))
    throw { code: "agent_changed", message: "changed meanwhile" };
  put(a);
};
/** The user edits the file of the first agent. */
const byHand = (over: Partial<Agent>) => put({ ...files[0].agent, ...over });
const sent = () => api.saveAgent.mock.calls.map(([a]) => a);

/** An answer that comes when told. */
function later<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const model = (value: string, efforts: string[]) => ({
  value,
  id: `claude-${value}-9`,
  name: value[0].toUpperCase() + value.slice(1),
  description: "",
  efforts,
  more: false,
});

beforeEach(() => {
  files = [
    entry(ARCHITECT, { builtin: true }),
    entry(IMPLEMENTER, { builtin: true }),
    entry(agent("tester", { skills: ["go-tests", "lost"] })),
  ];
  // New objects every time, as over the wire.
  api.listAgents.mockImplementation(async () => structuredClone(files));
  api.saveAgent.mockImplementation(save);
  api.createAgent.mockImplementation(async (name: string) => {
    const made = agent(name.toLowerCase().replaceAll(" ", "-"), { name });
    files = [...files, entry(made)];
    return made;
  });
  api.resetAgent.mockResolvedValue(undefined);
  api.deleteAgent.mockImplementation(async (id: string) => {
    files = files.filter((e) => e.agent.id !== id);
  });
  api.listSkills.mockResolvedValue([
    { name: "go-tests", path: "/s/go-tests/SKILL.md" },
    { name: "revmux:revmux", path: "/s/revmux/SKILL.md" },
  ]);
  api.agentFixedText.mockImplementation(async (a: Agent) => `may ${a.access}`);
  api.getClaudeInfo.mockResolvedValue({
    models: [model("opus", ["low", "high"]), model("sonnet", ["low"])],
    model: "sonnet",
    effort: null,
    commands: [],
    limits: {},
  });
  api.onClaudeInfoChanged.mockResolvedValue(() => {});
  dialog.confirmResetAgent.mockResolvedValue(true);
  dialog.confirmDeleteAgent.mockResolvedValue(true);
});
afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  // The last saves of the closed form answer.
  await settle();
  forgetKept();
  vi.clearAllMocks();
});

const section = (active = true) => (
  <AgentsSection
    settings={{} as Settings}
    onChanged={vi.fn()}
    highlight={new Set()}
    active={active}
  />
);

const open = async (name?: RegExp) => {
  const view = render(section());
  await screen.findByRole("button", { name: /^Architect/ });
  if (name) choose(name);
  return view;
};
const choose = (name: RegExp) => fireEvent.click(inList(name));
const inList = (name: RegExp) =>
  within(screen.getByRole("navigation", { name: "Agents" })).getByRole(
    "button",
    { name },
  );
const field = (name: string) => screen.getByRole("textbox", { name });
const value = (name: string) => (field(name) as HTMLInputElement).value;
const type = (name: string, text: string) =>
  fireEvent.change(field(name), { target: { value: text } });
const select = (name: string) =>
  screen.getByRole("combobox", { name }) as HTMLSelectElement;
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const noButton = (name: string | RegExp) =>
  expect(screen.queryByRole("button", { name })).toBeNull();
const settle = () => act(async () => {});

describe("saving", () => {
  it("saves the whole agent on blur, once", async () => {
    await open();
    type("Prompt", "Think.");
    expect(api.saveAgent).not.toHaveBeenCalled();
    fireEvent.blur(field("Prompt"));
    fireEvent.blur(field("Prompt"));
    expect(await screen.findByText("Saved")).toBeTruthy();
    fireEvent.blur(field("Prompt"));
    expect(api.saveAgent.mock.calls).toEqual([
      [{ ...ARCHITECT, prompt: "Think." }, ARCHITECT],
    ]);
    // It differs from the built-in one now.
    expect(await screen.findByRole("button", { name: /^Reset/ })).toBeTruthy();
  });

  it("does not send an empty prompt or name, and says why", async () => {
    await open();
    type("Prompt", " \n");
    fireEvent.blur(field("Prompt"));
    expect(screen.getByText("The prompt is empty")).toBeTruthy();
    type("Name", " ");
    fireEvent.blur(field("Name"));
    expect(screen.getByText("The name is empty")).toBeTruthy();
    type("Prompt", "Think.");
    fireEvent.blur(field("Prompt"));
    expect(api.saveAgent).not.toHaveBeenCalled();
    type("Name", "Ann");
    fireEvent.blur(field("Name"));
    expect(sent()).toEqual([{ ...ARCHITECT, name: "Ann", prompt: "Think." }]);
    await settle();
  });

  it("an answer keeps what is typed meanwhile", async () => {
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent, was: Agent) =>
      answer.promise.then(() => save(a, was)),
    );
    await open();
    type("Prompt", "One.");
    fireEvent.blur(field("Prompt"));
    type("Prompt", "One. Two");
    await act(async () => answer.resolve());
    await waitFor(() => expect(api.listAgents).toHaveBeenCalledTimes(2));
    await settle();
    expect(value("Prompt")).toBe("One. Two");
    // Typed back to what the files held at first: saved all the same.
    type("Prompt", ARCHITECT.prompt);
    fireEvent.blur(field("Prompt"));
    await settle();
    expect(files[0].agent.prompt).toBe(ARCHITECT.prompt);
  });

  it("switching agents in the middle of a save does not mix them", async () => {
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent, was: Agent) =>
      answer.promise.then(() => save(a, was)),
    );
    await open();
    type("Prompt", "Think.");
    fireEvent.blur(field("Prompt"));
    choose(/^Implementer/);
    type("Prompt", "Write.");
    fireEvent.blur(field("Prompt"));
    // Each has a queue of its own.
    expect(api.saveAgent.mock.calls.map(([a]) => [a.id, a.prompt])).toEqual([
      ["architect", "Think."],
      ["implementer", "Write."],
    ]);
    await act(async () => answer.resolve());
    await settle();
    expect(value("Prompt")).toBe("Write.");
    choose(/^Architect/);
    expect(value("Prompt")).toBe("Think.");
    expect(files.map((e) => e.agent.prompt).slice(0, 2)).toEqual([
      "Think.",
      "Write.",
    ]);
  });

  it("a failure is told where it happened and the text is sent again", async () => {
    const failure = { code: "error", message: "no disk" };
    // On blur, and once more when the agent is left.
    api.saveAgent.mockRejectedValueOnce(failure).mockRejectedValueOnce(failure);
    await open();
    type("Prompt", "Think.");
    fireEvent.blur(field("Prompt"));
    expect(await screen.findByText("no disk")).toBeTruthy();
    choose(/^Implementer/);
    await settle();
    expect(screen.getByText("no disk").closest("[hidden]")).toBeTruthy();
    choose(/^Architect/);
    expect(value("Prompt")).toBe("Think.");
    fireEvent.blur(field("Prompt"));
    await settle();
    expect(files[0].agent.prompt).toBe("Think.");
  });

  it("what was typed is saved without a blur", async () => {
    const view = await open();
    type("Prompt", "One.");
    choose(/^Implementer/);
    expect(api.saveAgent.mock.lastCall?.[0].prompt).toBe("One.");
    type("Prompt", "Two.");
    view.rerender(section(false));
    expect(api.saveAgent.mock.lastCall?.[0].prompt).toBe("Two.");
    view.rerender(section());
    type("Prompt", "Three.");
    view.unmount();
    // After the one on its way.
    await settle();
    expect(api.saveAgent.mock.lastCall?.[0].prompt).toBe("Three.");
    expect(api.saveAgent).toHaveBeenCalledTimes(3);
  });

  it("an invalid text is not saved by leaving, and is kept", async () => {
    await open();
    type("Prompt", "");
    choose(/^Implementer/);
    choose(/^Architect/);
    expect(value("Prompt")).toBe("");
    expect(api.saveAgent).not.toHaveBeenCalled();
  });

  it("reopened at once, it reads the files after the last save", async () => {
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent, was: Agent) =>
      answer.promise.then(() => save(a, was)),
    );
    const view = await open();
    type("Prompt", "Last words.");
    view.unmount();
    render(section());
    await settle();
    expect(screen.queryByRole("button", { name: /^Architect/ })).toBeNull();
    await act(async () => answer.resolve());
    await screen.findByRole("button", { name: /^Architect/ });
    expect(value("Prompt")).toBe("Last words.");
  });
});

describe("a file changed by hand", () => {
  const CLASH = /^The file was changed too/;

  it("shows, and what is typed elsewhere in the agent stays", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await open();
    type("Prompt", "Mine");
    byHand({ name: "Bob" });
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(value("Name")).toBe("Bob");
    expect(value("Prompt")).toBe("Mine");
    expect(screen.queryByText(CLASH)).toBeNull();
    fireEvent.blur(field("Prompt"));
    await settle();
    expect(files[0].agent).toEqual({
      ...ARCHITECT,
      name: "Bob",
      prompt: "Mine",
    });
  });

  it("is read again when the window gets the focus", async () => {
    await open();
    byHand({ name: "Bob" });
    fireEvent.focus(window);
    await waitFor(() => expect(value("Name")).toBe("Bob"));
  });

  it("is not written over by an agent read before", async () => {
    files[0] = entry({ ...ARCHITECT, access: "edit" }, { builtin: true });
    await open();
    byHand({ access: "read", prompt: "Theirs" });
    type("Name", "Ann");
    fireEvent.blur(field("Name"));
    await settle();
    // Merged, and saved again by itself.
    expect(sent()).toHaveLength(2);
    expect(files[0].agent).toEqual({
      ...ARCHITECT,
      name: "Ann",
      access: "read",
      prompt: "Theirs",
    });
    expect(value("Prompt")).toBe("Theirs");
    expect(button("Read").getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByText("changed meanwhile")).toBeNull();
  });

  it("is not written over when it is broken", async () => {
    await open();
    files[0] = { ...files[0], error: "architect.md: half a" };
    type("Name", "Ann");
    fireEvent.blur(field("Name"));
    expect(await screen.findByText("architect.md: half a")).toBeTruthy();
    expect(sent()).toHaveLength(1);
    // Mended: what was typed is still there, and saved.
    files[0] = entry({ ...ARCHITECT, prompt: "Theirs" }, { builtin: true });
    fireEvent.focus(window);
    await waitFor(() => expect(files[0].agent.name).toBe("Ann"));
    expect(files[0].agent.prompt).toBe("Theirs");
  });

  it("is not written over while the list cannot be read", async () => {
    await open();
    api.listAgents.mockRejectedValue({ code: "error", message: "no list" });
    byHand({ access: "edit" });
    type("Name", "Ann");
    for (let i = 0; i < 3; i++) {
      fireEvent.blur(field("Name"));
      await settle();
    }
    expect(files[0].agent.name).toBe("Architect");
    expect(value("Name")).toBe("Ann");
    expect(screen.getByText("changed meanwhile")).toBeTruthy();
    expect(screen.getByText("no list")).toBeTruthy();
  });

  /** The prompt changed on both sides, the name only here. */
  const clash = async () => {
    const view = await open();
    byHand({ prompt: "Theirs" });
    type("Name", "Ann");
    type("Prompt", "Mine");
    fireEvent.blur(field("Prompt"));
    await screen.findByText(CLASH);
    return view;
  };

  it("in the same field: asks, and saves nothing meanwhile", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await clash();
    expect(value("Prompt")).toBe("Mine");
    expect(screen.getByText("Theirs")).toBeTruthy();
    fireEvent.blur(field("Prompt"));
    choose(/^Implementer/);
    choose(/^Architect/);
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(screen.getByText(CLASH)).toBeTruthy();
    expect(sent()).toHaveLength(1);
    expect(files[0].agent).toEqual({ ...ARCHITECT, prompt: "Theirs" });
    fireEvent.click(button("Keep mine"));
    await settle();
    expect(files[0].agent).toEqual({
      ...ARCHITECT,
      name: "Ann",
      prompt: "Mine",
    });
    expect(screen.queryByText(CLASH)).toBeNull();
  });

  it("in the same field: the file's can be taken", async () => {
    await clash();
    fireEvent.click(button("Take the file's"));
    await settle();
    expect(value("Prompt")).toBe("Theirs");
    // The rest of what was typed is saved.
    expect(files[0].agent).toEqual({
      ...ARCHITECT,
      name: "Ann",
      prompt: "Theirs",
    });
    expect(screen.queryByText(CLASH)).toBeNull();
  });

  it("a clash is still asked about after the settings were closed", async () => {
    const view = await clash();
    view.unmount();
    render(section());
    expect(await screen.findByText(CLASH)).toBeTruthy();
    expect(value("Prompt")).toBe("Mine");
    expect(files[0].agent.prompt).toBe("Theirs");
  });

  it("access chosen here just now is asked about, not lowered unseen", async () => {
    files[0] = entry({ ...ARCHITECT, access: "edit" });
    await open();
    byHand({ access: "read" });
    // Back to what the file had: it differs from the file all the same.
    fireEvent.click(button("Read"));
    fireEvent.click(button("Edit code"));
    await screen.findByText(CLASH);
    expect(button("Edit code").getAttribute("aria-pressed")).toBe("true");
    expect(files[0].agent.access).toBe("read");
    fireEvent.click(button("Keep mine"));
    await settle();
    expect(files[0].agent.access).toBe("edit");
  });

  const reread = async () => {
    fireEvent.focus(window);
    await settle();
  };

  it("a failed save does not make the file's access the user's", async () => {
    await open();
    api.saveAgent.mockRejectedValueOnce({ code: "error", message: "no disk" });
    type("Name", "Ann");
    fireEvent.blur(field("Name"));
    await screen.findByText("no disk");
    byHand({ access: "edit" });
    await reread();
    expect(button("Edit code").getAttribute("aria-pressed")).toBe("true");
    byHand({ access: "read" });
    await reread();
    expect(button("Read").getAttribute("aria-pressed")).toBe("true");
    choose(/^Implementer/);
    await settle();
    expect(files[0].agent).toEqual({ ...ARCHITECT, name: "Ann" });
  });

  it("an access that was not saved does not hide a narrowing by hand", async () => {
    files[0] = entry({ ...ARCHITECT, access: "edit" });
    await open();
    api.saveAgent.mockRejectedValueOnce({ code: "error", message: "no disk" });
    fireEvent.click(button("Read"));
    await screen.findByText("no disk");
    fireEvent.click(button("Edit code"));
    byHand({ access: "read" });
    await reread();
    choose(/^Implementer/);
    await settle();
    expect(files[0].agent.access).toBe("read");
    choose(/^Architect/);
    // Chosen since the file was read: the user is asked.
    expect(screen.getByText(CLASH)).toBeTruthy();
  });

  it("stops after three refusals in a row, until the next blur", async () => {
    await open();
    api.saveAgent.mockRejectedValue({
      code: "agent_changed",
      message: "changed meanwhile",
    });
    type("Name", "Ann");
    fireEvent.blur(field("Name"));
    for (let i = 0; i < 10; i++) await reread();
    expect(sent()).toHaveLength(3);
    expect(screen.getByText("changed meanwhile")).toBeTruthy();
    expect(value("Name")).toBe("Ann");
    api.saveAgent.mockImplementation(save);
    fireEvent.blur(field("Name"));
    await settle();
    expect(files[0].agent.name).toBe("Ann");
    expect(screen.queryByText("changed meanwhile")).toBeNull();
  });

  it("a refused save of closed settings is merged when they open", async () => {
    const view = await open();
    byHand({ access: "edit" });
    type("Name", "Ann");
    view.unmount();
    await settle();
    expect(files[0].agent.name).toBe("Architect");
    render(section());
    await waitFor(() => expect(files[0].agent.name).toBe("Ann"));
    expect(files[0].agent.access).toBe("edit");
  });

  it("a clash holds back an access chosen here until it is answered", async () => {
    files[0] = entry({ ...ARCHITECT, model: { model: null, effort: null } });
    await open();
    byHand({ model: { model: "sonnet", effort: null } });
    fireEvent.change(select("Model"), { target: { value: "opus" } });
    fireEvent.click(button("Edit code"));
    await settle();
    expect(files[0].agent.access).toBe("read");
    expect(screen.getByText(CLASH)).toBeTruthy();
    fireEvent.click(button("Take the file's"));
    await settle();
    expect(files[0].agent.model.model).toBe("sonnet");
    expect(files[0].agent.access).toBe("edit");
  });
});

describe("answers that do not come", () => {
  it("a save without an answer stops nothing, and a late one is ignored", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent, was: Agent) =>
      answer.promise.then(() => save(a, was)),
    );
    await open();
    type("Prompt", "One.");
    fireEvent.blur(field("Prompt"));
    const read = api.listAgents.mock.calls.length;
    await act(() => vi.advanceTimersByTimeAsync(9_000));
    expect(api.listAgents.mock.calls.length).toBe(read);
    await act(() => vi.advanceTimersByTimeAsync(6_000));
    expect(api.listAgents.mock.calls.length).toBeGreaterThan(read);
    expect(screen.getByText(/^No answer/)).toBeTruthy();
    expect(value("Prompt")).toBe("One.");
    type("Prompt", "One. Two.");
    await act(async () => answer.resolve());
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    // It was written after all. Whose it is cannot be told: the user is asked.
    expect(value("Prompt")).toBe("One. Two.");
    expect(screen.getByText(/changed too/)).toBeTruthy();
    fireEvent.click(button("Keep mine"));
    await settle();
    expect(files[0].agent.prompt).toBe("One. Two.");
    expect(screen.queryByText(/^No answer/)).toBeNull();
  });

  it("a save that failed after the settings were closed is told", async () => {
    const answer = later<void>();
    api.saveAgent.mockReturnValueOnce(answer.promise);
    const view = await open();
    type("Prompt", "Last words.");
    view.unmount();
    await act(async () => answer.reject({ code: "error", message: "no disk" }));
    const again = render(section());
    expect(await screen.findByText("no disk")).toBeTruthy();
    expect(value("Prompt")).toBe("Last words.");
    expect(files[0].agent.prompt).toBe(ARCHITECT.prompt);
    fireEvent.blur(field("Prompt"));
    await settle();
    expect(files[0].agent.prompt).toBe("Last words.");
    expect(screen.queryByText("no disk")).toBeNull();
    again.unmount();
    render(section());
    await screen.findByRole("button", { name: /^Architect/ });
    expect(screen.queryByText("no disk")).toBeNull();
  });

  it("after a reset nothing can be changed until the agent is read again", async () => {
    files[0] = entry(
      { ...ARCHITECT, prompt: "Other." },
      { builtin: true, changed: true },
    );
    await open();
    const answer = later<AgentEntry[]>();
    api.resetAgent.mockImplementation(async () => {
      files[0] = entry(ARCHITECT, { builtin: true });
      api.listAgents.mockReturnValueOnce(answer.promise);
    });
    fireEvent.click(button("Reset to default"));
    await settle();
    expect(field("Prompt").matches(":disabled")).toBe(true);
    fireEvent.click(button("Edit code"));
    fireEvent.blur(field("Prompt"));
    await act(async () => answer.resolve(files));
    expect(value("Prompt")).toBe(ARCHITECT.prompt);
    expect(field("Prompt").matches(":disabled")).toBe(false);
    expect(api.saveAgent).not.toHaveBeenCalled();
    expect(files[0].agent).toEqual(ARCHITECT);
  });
});

describe("choices", () => {
  it("Edit hides the servers, but keeps them in the file", async () => {
    await open();
    expect(button("Remove codebase-memory")).toBeTruthy();
    expect(await screen.findByText("may read")).toBeTruthy();
    fireEvent.click(button("Edit code"));
    expect(await screen.findByText("may edit")).toBeTruthy();
    noButton("Remove codebase-memory");
    const all = screen.getAllByText("All of yours, as in any chat");
    expect(all.filter((e) => !e.closest("[hidden]"))).toHaveLength(1);
    expect(files[0].agent.mcp).toEqual(["codebase_memory", "jira"]);
    fireEvent.click(button("Read"));
    await settle();
    expect(button("Remove codebase-memory")).toBeTruthy();
    expect(files[0].agent).toEqual(ARCHITECT);
  });

  it("servers are removed and put back in the same order", async () => {
    await open();
    fireEvent.click(button("Remove codebase-memory"));
    expect(api.saveAgent.mock.lastCall?.[0].mcp).toEqual(["jira"]);
    fireEvent.click(button("Add codebase-memory"));
    await settle();
    expect(files[0].agent.mcp).toEqual(["codebase_memory", "jira"]);
  });

  it("a late answer about another access is not shown", async () => {
    const slow = later<string>();
    api.agentFixedText.mockReturnValueOnce(slow.promise);
    await open();
    fireEvent.click(button("Edit code"));
    expect(await screen.findByText("may edit")).toBeTruthy();
    await act(async () => slow.resolve("may read"));
    expect(screen.queryByText("may read")).toBeNull();
  });

  it("chooses a model and an effort it has", async () => {
    await open();
    await waitFor(() => expect(select("Model").value).toBe("opus"));
    const options = (name: string) =>
      [...select(name).options].map((o) => o.text);
    await waitFor(() =>
      expect(options("Model")).toEqual(["Default", "Opus", "Sonnet"]),
    );
    expect(options("Effort")).toEqual(["Default", "low", "high"]);
    fireEvent.change(select("Model"), { target: { value: "sonnet" } });
    // The chosen effort is not hidden, though this model has none such.
    expect(options("Effort")).toEqual(["Default", "low", "high"]);
    fireEvent.change(select("Effort"), { target: { value: "" } });
    await settle();
    expect(files[0].agent.model).toEqual({ model: "sonnet", effort: null });
    fireEvent.change(select("Model"), { target: { value: "" } });
    await settle();
    expect(files[0].agent.model).toEqual({ model: null, effort: null });
    // Of the model the user's settings name.
    expect(options("Effort")).toEqual(["Default", "low"]);
  });

  it("shows a model Claude Code does not list", async () => {
    files[2].agent.model = { model: "claude-old-1", effort: null };
    api.getClaudeInfo.mockRejectedValue({
      code: "error",
      message: "no claude",
    });
    await open(/^Tester/);
    expect(select("Model").value).toBe("claude-old-1");
    const told = await screen.findAllByText(/no claude/);
    expect(told.length).toBeGreaterThan(0);
  });

  it("adds and removes skills, and marks one that is not here", async () => {
    await open(/^Tester/);
    expect(await screen.findByText("not on this machine")).toBeTruthy();
    const input = screen.getByRole("combobox", { name: "Add a skill" });
    const add = (text: string) => {
      fireEvent.change(input, { target: { value: text } });
      fireEvent.keyDown(input, { key: "Enter" });
    };
    add(" ");
    add("go-tests");
    expect(api.saveAgent).not.toHaveBeenCalled();
    add(" revmux:revmux ");
    fireEvent.click(button("Remove lost"));
    await settle();
    expect(files[2].agent.skills).toEqual(["go-tests", "revmux:revmux"]);
    expect(screen.queryByText("not on this machine")).toBeNull();
    // Without Enter too.
    fireEvent.change(input, { target: { value: "late" } });
    choose(/^Architect/);
    await settle();
    expect(files[2].agent.skills).toContain("late");
  });

  it("Escape drops a skill being typed", async () => {
    await open(/^Tester/);
    const input = screen.getByRole("combobox", { name: "Add a skill" });
    fireEvent.change(input, { target: { value: "la" } });
    // Handled: the settings do not take it.
    expect(fireEvent.keyDown(input, { key: "Escape" })).toBe(false);
    expect((input as HTMLInputElement).value).toBe("");
    expect(fireEvent.keyDown(input, { key: "Escape" })).toBe(true);
    fireEvent.blur(input);
    expect(api.saveAgent).not.toHaveBeenCalled();
  });
});

describe("commands", () => {
  const QA = agent("qa", { access: "commands", commands: ["go test"] });
  const input = () => field("Add a command");
  const add = (text: string) => {
    type("Add a command", text);
    fireEvent.keyDown(input(), { key: "Enter" });
  };

  it("are only for an agent that runs tests", async () => {
    await open();
    expect(screen.queryByText("Commands that run its tests")).toBeNull();
    fireEvent.click(button("Run tests"));
    expect(screen.getByText("Commands that run its tests")).toBeTruthy();
    await settle();
    expect(files[0].agent.access).toBe("commands");
  });

  it("are added and removed", async () => {
    files.push(entry(QA));
    await open(/^Qa/);
    add("go test");
    expect(api.saveAgent).not.toHaveBeenCalled();
    add(" make  test ");
    expect(input().getAttribute("aria-invalid")).toBe("true");
    expect(api.saveAgent).not.toHaveBeenCalled();
    add(" npm run test:unit ");
    fireEvent.click(button("Remove go test"));
    await settle();
    expect(files[3].agent.commands).toEqual(["npm run test:unit"]);
    // What the agent is told names them.
    const asked = api.agentFixedText.mock.lastCall?.[0] as Agent;
    expect(asked.commands).toEqual(["npm run test:unit"]);
  });

  it("one with a meaning for the shell is not saved", async () => {
    files.push(entry(QA));
    await open(/^Qa/);
    for (const bad of ["go test; rm", "a|b", "-x", "$(a)", "go test *"]) {
      add(bad);
      expect(screen.getByText(/Plain words only/)).toBeTruthy();
    }
    expect(fireEvent.keyDown(input(), { key: "Escape" })).toBe(false);
    expect(screen.queryByText(/Plain words only/)).toBeNull();
    fireEvent.blur(input());
    expect(api.saveAgent).not.toHaveBeenCalled();
  });
});

describe("the list", () => {
  it("reset asks first", async () => {
    files[0] = entry(
      { ...ARCHITECT, prompt: "Other." },
      { builtin: true, changed: true },
    );
    api.resetAgent.mockImplementation(async () => {
      files[0] = entry(ARCHITECT, { builtin: true });
    });
    dialog.confirmResetAgent.mockResolvedValueOnce(false);
    await open();
    noButton("Delete");
    fireEvent.click(button("Reset to default"));
    await settle();
    expect(dialog.confirmResetAgent).toHaveBeenCalledWith("Architect");
    expect(api.resetAgent).not.toHaveBeenCalled();
    // What cannot be saved goes too.
    type("Name", "");
    fireEvent.click(button("Reset to default"));
    await waitFor(() => expect(value("Prompt")).toBe(ARCHITECT.prompt));
    expect(api.resetAgent).toHaveBeenCalledWith("architect");
    expect(value("Name")).toBe("Architect");
    noButton("Reset to default");
  });

  it("a new agent is created and chosen", async () => {
    await open();
    fireEvent.click(button("+ New agent"));
    fireEvent.change(field("Name of the new agent"), {
      target: { value: "Unit QA" },
    });
    fireEvent.click(button("Create"));
    await waitFor(() => expect(value("Name")).toBe("Unit QA"));
    expect(api.createAgent.mock.calls).toEqual([["Unit QA"]]);
    expect(inList(/^Unit QA/).getAttribute("aria-current")).toBe("true");
    expect(button("+ New agent")).toBeTruthy();
  });

  it("a new agent gets nothing typed for a deleted one of its id", async () => {
    const view = await open(/^Tester/);
    api.saveAgent.mockRejectedValueOnce({ code: "error", message: "no disk" });
    fireEvent.click(button("Edit code"));
    // Deleted by hand, with the text of the form not saved.
    files = files.slice(0, 2);
    view.unmount();
    await settle();
    await open();
    fireEvent.click(button("+ New agent"));
    type("Name of the new agent", "Tester");
    fireEvent.click(button("Create"));
    await waitFor(() => expect(value("Name")).toBe("Tester"));
    expect(button("Read").getAttribute("aria-pressed")).toBe("true");
    choose(/^Architect/);
    await settle();
    expect(files[2].agent.access).toBe("read");
  });

  it("a name that is refused is kept with the reason", async () => {
    api.createAgent.mockRejectedValue({ code: "error", message: "no disk" });
    await open();
    fireEvent.click(button("+ New agent"));
    expect(button("Create")).toHaveProperty("disabled", true);
    type("Name of the new agent", "Docs");
    fireEvent.click(button("Create"));
    expect(await screen.findByText("no disk")).toBeTruthy();
    expect(value("Name of the new agent")).toBe("Docs");
  });

  it("delete asks first, and nothing brings the agent back", async () => {
    dialog.confirmDeleteAgent.mockResolvedValueOnce(false);
    const view = await open(/^Tester/);
    noButton("Reset to default");
    fireEvent.click(button("Delete"));
    await settle();
    expect(api.deleteAgent).not.toHaveBeenCalled();
    fireEvent.click(button("Delete"));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: /^Tester/ })).toBeNull(),
    );
    expect(value("Name")).toBe("Architect");
    view.unmount();
    expect(api.saveAgent).not.toHaveBeenCalled();
  });

  it("tells why an agent cannot be deleted", async () => {
    api.deleteAgent.mockRejectedValue({
      code: "error",
      message: "The pipeline's step `Tests` uses this agent",
    });
    await open(/^Tester/);
    fireEvent.click(button("Delete"));
    expect(await screen.findByText(/step `Tests` uses/)).toBeTruthy();
    expect(value("Name")).toBe("Tester");
  });

  it("a broken built-in shows its error and Reset only", async () => {
    files[0] = entry(ARCHITECT, {
      builtin: true,
      changed: true,
      error: "/a/architect.md: garbage",
    });
    await open();
    expect(screen.getByText("/a/architect.md: garbage")).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: "Prompt" })).toBeNull();
    api.resetAgent.mockImplementation(async () => {
      files[0] = entry(ARCHITECT, { builtin: true });
    });
    fireEvent.click(button("Reset to default"));
    await screen.findByRole("textbox", { name: "Prompt" });
    expect(value("Prompt")).toBe(ARCHITECT.prompt);
  });

  it("a broken file of the user is not edited over", async () => {
    files[2] = entry(agent("tester", { prompt: "" }), {
      error: "/a/tester.md: garbage",
    });
    files.push(
      entry(agent("My Agent", { prompt: "" }), {
        error: "/a/My Agent.md: not an id",
      }),
    );
    const view = await open(/^Tester/);
    expect(screen.getByText("/a/tester.md: garbage")).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: "Prompt" })).toBeNull();
    noButton("Reset to default");
    expect(button("Delete")).toBeTruthy();
    choose(/^My Agent/);
    expect(screen.getByText("/a/My Agent.md: not an id")).toBeTruthy();
    // The backend takes only ids.
    noButton("Delete");
    view.unmount();
    expect(api.saveAgent).not.toHaveBeenCalled();
  });

  it("tells when the folder cannot be read", async () => {
    api.listAgents.mockRejectedValue({ code: "error", message: "cannot read" });
    render(section());
    expect(await screen.findByText("cannot read")).toBeTruthy();
  });

  it("asks nothing while another section is shown", async () => {
    render(section(false));
    await settle();
    expect(api.listAgents).not.toHaveBeenCalled();
    expect(api.getClaudeInfo).not.toHaveBeenCalled();
  });
});
