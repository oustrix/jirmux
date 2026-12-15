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
    agent_env: [{ name: "HTTP_PROXY", value: "http://p" }],
    status_order: ["progress", "review"],
    default_status_order: ["to do", "progress", "review"],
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
      [{ name: "HTTP_PROXY", value: "http://p" }],
      ["progress", "review"],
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
        [{ name: "HTTP_PROXY", value: "http://p" }],
        ["progress", "review"],
      ),
    );
  });
});

describe("Settings agent env", () => {
  const type = (label: string, value: string) =>
    fireEvent.change(screen.getByLabelText(label), { target: { value } });

  it("edits and sends agent env", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    const first = (await screen.findByLabelText(
      "Variable name 1",
    )) as HTMLInputElement;
    expect(first.value).toBe("HTTP_PROXY");
    fireEvent.click(screen.getByText("Add variable"));
    type("Variable name 2", "NO_PROXY");
    type("Variable value 2", "localhost");
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() =>
      expect(api.saveSettings).toHaveBeenCalledWith(
        "https://jira.example",
        ["/r"],
        undefined,
        false,
        [
          { name: "HTTP_PROXY", value: "http://p" },
          { name: "NO_PROXY", value: "localhost" },
        ],
        ["progress", "review"],
      ),
    );
  });

  it("drops empty-name rows", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    await screen.findByLabelText("Variable name 1");
    fireEvent.click(screen.getByText("Add variable"));
    type("Variable value 2", "orphan");
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() =>
      expect(api.saveSettings).toHaveBeenCalledWith(
        "https://jira.example",
        ["/r"],
        undefined,
        false,
        [{ name: "HTTP_PROXY", value: "http://p" }],
        ["progress", "review"],
      ),
    );
  });

  it("rejects invalid name", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    await screen.findByLabelText("Variable name 1");
    type("Variable name 1", "1X");
    fireEvent.click(screen.getByText("Save"));
    expect(
      await screen.findByText("Invalid environment variable name: 1X"),
    ).toBeTruthy();
    expect(api.saveSettings).not.toHaveBeenCalled();
  });

  it("rejects duplicate names", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    await screen.findByLabelText("Variable name 1");
    fireEvent.click(screen.getByText("Add variable"));
    type("Variable name 2", " HTTP_PROXY ");
    fireEvent.click(screen.getByText("Save"));
    expect(
      await screen.findByText("Duplicate environment variable: HTTP_PROXY"),
    ).toBeTruthy();
    expect(api.saveSettings).not.toHaveBeenCalled();
  });
});

describe("Settings column order", () => {
  it("edits the order one status per line and drops blank lines", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    const area = (await screen.findByLabelText(
      "Column order",
    )) as HTMLTextAreaElement;
    expect(area.value).toBe("progress\nreview");

    fireEvent.change(area, { target: { value: " review \n\nprogress" } });
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(api.saveSettings).toHaveBeenCalled());
    expect(api.saveSettings.mock.calls[0][5]).toEqual(["review", "progress"]);
  });

  it("resets to the default order", async () => {
    loaded(false);
    render(<Settings onSaved={vi.fn()} updater={updater} />);
    const area = (await screen.findByLabelText(
      "Column order",
    )) as HTMLTextAreaElement;
    fireEvent.click(screen.getByText("Reset to default"));
    expect(area.value).toBe("to do\nprogress\nreview");
  });
});
