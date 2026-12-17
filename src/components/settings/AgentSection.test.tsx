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
  repo_roots: [],
  has_token: false,
  jira_insecure_tls: false,
  agent_env: [{ name: "FOO", value: "1" }],
  status_order: [],
  default_status_order: [],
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
        ...base,
        agent_env: [{ name: "FOO", value: "2" }],
      }),
    );
  });

  it("backend reserved name marks the row", async () => {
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
    expect(api.setAgentEnv).toHaveBeenCalledTimes(2);
    expect(api.setAgentEnv).toHaveBeenLastCalledWith([
      { name: "FOO", value: "1" },
    ]);
  });
});
