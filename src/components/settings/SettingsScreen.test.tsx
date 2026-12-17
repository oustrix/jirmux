import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ getSettings: vi.fn() }));
vi.mock("../../api", () => api);
vi.mock("./JiraSection", () => ({
  default: () => (
    <div>
      jira stub <input aria-label="stub input" />
    </div>
  ),
}));
vi.mock("./ReposSection", () => ({ default: () => <div>repos stub</div> }));
vi.mock("./AgentSection", () => ({ default: () => <div>agent stub</div> }));
vi.mock("./BoardSection", () => ({ default: () => <div>board stub</div> }));

import SettingsScreen from "./SettingsScreen";

const updater = {
  version: "0.1.5",
  state: { kind: "idle" as const },
  check: vi.fn(),
  install: vi.fn(),
  restart: vi.fn(),
};

const onClose = vi.fn();

beforeEach(() => {
  onClose.mockReset();
  api.getSettings.mockReset().mockResolvedValue({
    jira_url: "",
    repo_roots: [],
    has_token: false,
    jira_insecure_tls: false,
    agent_env: [],
    status_order: [],
  });
});
afterEach(cleanup);

const open = async () => {
  render(<SettingsScreen onClose={onClose} updater={updater} />);
  await screen.findByText(/jira stub/);
};
const search = () => screen.getByLabelText("Search settings");
const item = (name: string) => screen.getByRole("button", { name });

describe("SettingsScreen", () => {
  it("opens Jira first and switches sections", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    expect(await screen.findByText("repos stub")).toBeTruthy();
  });

  it("Back to board and Esc close", async () => {
    await open();
    fireEvent.click(screen.getByText("‹ Back to board"));
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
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

  it("search dims sections without hits", async () => {
    await open();
    fireEvent.click(item("Repositories"));
    fireEvent.change(search(), { target: { value: "cert" } });
    await waitFor(() => expect(screen.getByText(/jira stub/)).toBeTruthy());
    expect(item("Agent").getAttribute("aria-disabled")).toBe("true");
    expect(item("Jira").getAttribute("aria-disabled")).toBe("false");
  });

  it("Cmd+F focuses search", async () => {
    await open();
    fireEvent.keyDown(window, { key: "f", metaKey: true });
    expect(document.activeElement).toBe(search());
  });

  it("shows No results for zzz", async () => {
    await open();
    fireEvent.change(search(), { target: { value: "zzz" } });
    expect(screen.getByText("No results")).toBeTruthy();
  });
});
