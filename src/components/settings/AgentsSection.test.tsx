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

import AgentsSection from "./AgentsSection";

const agent = (id: string, over: Partial<Agent> = {}): Agent => ({
  id,
  name: id[0].toUpperCase() + id.slice(1),
  prompt: `Be the ${id}.`,
  model: { model: null, effort: null },
  access: "read",
  skills: [],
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
  api.listAgents.mockImplementation(async () => files);
  api.saveAgent.mockImplementation(async (a: Agent) => put(a));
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
afterEach(() => {
  cleanup();
  vi.useRealTimers();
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
      [{ ...ARCHITECT, prompt: "Think." }],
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
    expect(api.saveAgent.mock.calls).toEqual([
      [{ ...ARCHITECT, name: "Ann", prompt: "Think." }],
    ]);
    await settle();
  });

  it("an answer keeps what is typed meanwhile", async () => {
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent) =>
      answer.promise.then(() => put(a)),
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
    api.saveAgent.mockImplementationOnce((a: Agent) =>
      answer.promise.then(() => put(a)),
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

  it("a file changed by hand shows, except where something is typed", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await open();
    type("Prompt", "Mine");
    put({ ...ARCHITECT, name: "Bob", prompt: "Theirs" });
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(value("Name")).toBe("Bob");
    expect(value("Prompt")).toBe("Mine");
    fireEvent.blur(field("Prompt"));
    await settle();
    expect(files[0].agent).toEqual({
      ...ARCHITECT,
      name: "Bob",
      prompt: "Mine",
    });
  });

  it("reopened at once, it reads the files after the last save", async () => {
    const answer = later<void>();
    api.saveAgent.mockImplementationOnce((a: Agent) =>
      answer.promise.then(() => put(a)),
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
