import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
}));
vi.mock("../api", () => api);
vi.mock("./AboutBlock", () => ({ default: () => null }));

import Settings from "./Settings";

const updater = {
  version: "0.1.2",
  state: { kind: "idle" as const },
  check: vi.fn(),
  install: vi.fn(),
  restart: vi.fn(),
};

beforeEach(() => {
  api.getSettings.mockReset();
  api.saveSettings.mockReset().mockResolvedValue(undefined);
});
afterEach(cleanup);

const loaded = (insecure: boolean) =>
  api.getSettings.mockResolvedValue({
    jira_url: "https://jira.example",
    repo_roots: ["/r"],
    has_token: true,
    jira_insecure_tls: insecure,
    agent_env: [],
  });

describe("Settings TLS checkbox", () => {
  it("shows the saved flag and sends it on save", async () => {
    loaded(false);
    const onSaved = vi.fn();
    render(<Settings onSaved={onSaved} updater={updater} />);
    const box = (await screen.findByLabelText(
      "Skip Jira TLS certificate verification",
    )) as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.queryByText(/Insecure/)).toBeNull();

    fireEvent.click(box);
    expect(screen.getByText(/Insecure/)).toBeTruthy();
    fireEvent.click(screen.getByText("Save"));

    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.saveSettings).toHaveBeenCalledWith(
      "https://jira.example",
      ["/r"],
      undefined,
      true,
      [],
    );
  });

  it("keeps the flag on when it was saved on", async () => {
    loaded(true);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    const box = (await screen.findByLabelText(
      "Skip Jira TLS certificate verification",
    )) as HTMLInputElement;
    expect(box.checked).toBe(true);
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() =>
      expect(api.saveSettings).toHaveBeenCalledWith(
        "https://jira.example",
        ["/r"],
        undefined,
        true,
        [],
      ),
    );
  });
});
