import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ setAgentEnv: vi.fn() }));
vi.mock("../../api", () => api);

import AgentSection, { envToSend } from "./AgentSection";

describe("envToSend", () => {
  it("keeps the saved variable when a saved row becomes invalid", () => {
    const saved = [{ name: "HTTP_PROXY", value: "p" }];
    const r = envToSend(saved, [{ name: "1BAD", value: "p" }]);
    expect(r.send).toEqual(saved);
    expect(r.errors.get(0)).toBe("Invalid environment variable name: 1BAD");
  });

  it("omits a new duplicate row with an error", () => {
    const r = envToSend(
      [{ name: "X", value: "1" }],
      [
        { name: "X", value: "1" },
        { name: "X", value: "2" },
      ],
    );
    expect(r.send).toEqual([{ name: "X", value: "1" }]);
    expect(r.errors.get(1)).toBe("Duplicate environment variable: X");
  });

  it("omits an empty-name row without an error", () => {
    const r = envToSend([], [{ name: "  ", value: "v" }]);
    expect(r.send).toEqual([]);
    expect(r.errors.size).toBe(0);
  });
});

const base: Settings = {
  jira_url: "",
  repo_root: null,
  has_token: false,
  jira_insecure_tls: false,
  bitbucket_url: "",
  bitbucket_insecure_tls: false,
  agent_env: [{ name: "FOO", value: "1" }],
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

function mount(settings: Settings = base) {
  return render(
    <AgentSection
      settings={settings}
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );
}

beforeEach(() => {
  api.setAgentEnv.mockReset().mockResolvedValue(undefined);
  onChanged.mockReset();
});
afterEach(cleanup);

describe("AgentSection", () => {
  it("saves on row blur", async () => {
    mount();
    const value = screen.getByLabelText("Variable value 1");
    fireEvent.change(value, { target: { value: "2" } });
    fireEvent.blur(value);
    await waitFor(() =>
      expect(api.setAgentEnv).toHaveBeenCalledWith([
        { name: "FOO", value: "2" },
      ]),
    );
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith({
        agent_env: [{ name: "FOO", value: "2" }],
      }),
    );
  });

  it("backend reserved name marks the row", async () => {
    api.setAgentEnv.mockRejectedValueOnce({
      code: "reserved_var",
      message: "Reserved shell variable: PATH",
      detail: "PATH",
    });
    mount();
    fireEvent.click(screen.getByText("+ Add variable"));
    const name = screen.getByLabelText("Variable name 2");
    fireEvent.change(name, { target: { value: "PATH" } });
    fireEvent.blur(name);
    await screen.findByText("Reserved shell variable: PATH");
    expect(api.setAgentEnv).toHaveBeenCalledTimes(2);
    expect(api.setAgentEnv).toHaveBeenLastCalledWith([
      { name: "FOO", value: "1" },
    ]);
  });

  it("reserved-name retry follows the code, not the message text", async () => {
    api.setAgentEnv.mockRejectedValueOnce({
      code: "reserved_var",
      message: "PATH is taken by zsh",
      detail: "PATH",
    });
    mount();
    fireEvent.click(screen.getByText("+ Add variable"));
    const name = screen.getByLabelText("Variable name 2");
    fireEvent.change(name, { target: { value: "PATH" } });
    fireEvent.blur(name);
    await screen.findByText("PATH is taken by zsh");
    expect(api.setAgentEnv).toHaveBeenCalledTimes(2);
    expect(api.setAgentEnv).toHaveBeenLastCalledWith([
      { name: "FOO", value: "1" },
    ]);
  });

  it("a generic error with reserved-like text is not retried", async () => {
    api.setAgentEnv.mockRejectedValueOnce({
      code: "error",
      message: "Reserved shell variable: PATH",
    });
    mount();
    fireEvent.click(screen.getByText("+ Add variable"));
    const name = screen.getByLabelText("Variable name 2");
    fireEvent.change(name, { target: { value: "PATH" } });
    fireEvent.blur(name);
    await screen.findByText("Reserved shell variable: PATH");
    expect(api.setAgentEnv).toHaveBeenCalledTimes(1);
  });
});

describe("AgentSection saving rules", () => {
  it("saves a renamed saved row", async () => {
    mount();
    const name = screen.getByLabelText("Variable name 1");
    fireEvent.change(name, { target: { value: "BAR" } });
    fireEvent.blur(name);
    await waitFor(() =>
      expect(api.setAgentEnv).toHaveBeenCalledWith([
        { name: "BAR", value: "1" },
      ]),
    );
  });

  it("saves immediately when a row is removed", async () => {
    mount();
    fireEvent.click(screen.getByLabelText("Remove variable 1"));
    await waitFor(() => expect(api.setAgentEnv).toHaveBeenCalledWith([]));
  });

  it("keeps the saved variable when a saved row is edited invalid", async () => {
    mount();
    const name = screen.getByLabelText("Variable name 1");
    fireEvent.change(name, { target: { value: "1BAD" } });
    fireEvent.blur(name);
    await screen.findByText("Invalid environment variable name: 1BAD");
    expect(api.setAgentEnv).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("+ Add variable"));
    const n2 = screen.getByLabelText("Variable name 2");
    fireEvent.change(n2, { target: { value: "NEW" } });
    fireEvent.blur(n2);
    await waitFor(() =>
      expect(api.setAgentEnv).toHaveBeenCalledWith([
        { name: "FOO", value: "1" },
        { name: "NEW", value: "" },
      ]),
    );
  });

  it("does not delete a variable when an invalid edit queues behind a rename", async () => {
    let release: () => void = () => {};
    api.setAgentEnv.mockImplementationOnce(
      () => new Promise<void>((r) => (release = r)),
    );
    mount();
    const name = screen.getByLabelText("Variable name 1");
    fireEvent.change(name, { target: { value: "BAR" } });
    fireEvent.blur(name);
    await waitFor(() => expect(api.setAgentEnv).toHaveBeenCalledTimes(1));
    fireEvent.change(name, { target: { value: "1BAD" } });
    fireEvent.blur(name);
    // a second change forces a send while the first is still in flight
    fireEvent.click(screen.getByText("+ Add variable"));
    const n2 = screen.getByLabelText("Variable name 2");
    fireEvent.change(n2, { target: { value: "NEW" } });
    fireEvent.blur(n2);
    release();
    await waitFor(() => expect(api.setAgentEnv).toHaveBeenCalledTimes(2));
    expect(api.setAgentEnv).toHaveBeenLastCalledWith([
      { name: "BAR", value: "1" },
      { name: "NEW", value: "" },
    ]);
  });

  it("marks a rename onto another saved row's name as duplicate", async () => {
    mount({
      ...base,
      agent_env: [
        { name: "A", value: "1" },
        { name: "B", value: "2" },
      ],
    });
    const name = screen.getByLabelText("Variable name 1");
    fireEvent.change(name, { target: { value: "B" } });
    fireEvent.blur(name);
    await screen.findByText("Duplicate environment variable: B");
    expect(api.setAgentEnv).not.toHaveBeenCalled();
  });
});
