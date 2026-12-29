import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../bindings/Settings";

const api = vi.hoisted(() => ({
  getSettings: vi.fn(),
  connectJira: vi.fn(),
  setRepoRoot: vi.fn(),
}));
const dialog = vi.hoisted(() => ({
  pickFolder: vi.fn(),
  homeDir: vi.fn(),
  tildify: (p: string) => p,
}));
vi.mock("../api", () => api);
vi.mock("../dialog", () => dialog);

import Onboarding from "./Onboarding";

const empty: Settings = {
  jira_url: "",
  repo_root: null,
  has_token: false,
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

const onDone = vi.fn();

async function setup() {
  render(<Onboarding onDone={onDone} />);
  await screen.findByText("Connect to Jira");
}

function fill(url: string, token: string) {
  fireEvent.change(screen.getByLabelText("Server URL"), {
    target: { value: url },
  });
  if (token)
    fireEvent.change(screen.getByLabelText("Token"), {
      target: { value: token },
    });
}

beforeEach(() => {
  api.getSettings.mockReset().mockResolvedValue(empty);
  api.connectJira.mockReset().mockResolvedValue(undefined);
  api.setRepoRoot.mockReset().mockResolvedValue(undefined);
  dialog.pickFolder.mockReset();
  dialog.homeDir.mockReset().mockResolvedValue("/Users/me");
  onDone.mockReset();
});
afterEach(cleanup);

describe("Onboarding", () => {
  it("shows Loading until settings arrive", async () => {
    render(<Onboarding onDone={onDone} />);
    expect(screen.getByText("Loading…")).toBeTruthy();
    await screen.findByText("Connect to Jira");
  });

  it("starts from defaults and shows the error when settings fail", async () => {
    api.getSettings.mockRejectedValue({ code: "error", message: "boom" });
    await setup();
    expect(screen.getByText("boom")).toBeTruthy();
  });

  it("step 2 unreachable until Connect succeeds", async () => {
    api.connectJira.mockRejectedValue({ code: "error", message: "nope" });
    await setup();
    fill("https://jira.example", "tok");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("nope");
    expect(screen.getByText("Connect to Jira")).toBeTruthy();
    expect(screen.queryByText("Where are your repositories?")).toBeNull();
  });

  it("Connect with empty token shows an error without calling connectJira", async () => {
    await setup();
    fill("https://jira.example", "");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Enter a token (PAT)");
    expect(api.connectJira).not.toHaveBeenCalled();
  });

  it("tls error offers toggle and retry", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "tls", message: "cert" });
    await setup();
    expect(screen.queryByRole("switch")).toBeNull();
    fill("https://jira.example", "tok");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByRole("switch", { name: "Skip TLS verification" });
    fireEvent.click(
      screen.getByRole("switch", { name: "Skip TLS verification" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://jira.example",
      "tok",
      true,
    );
  });

  it("moves to step 2 after success; Skip and Open board call onDone", async () => {
    await setup();
    fill("https://jira.example", "tok");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    fireEvent.click(screen.getByRole("button", { name: "Skip" }));
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(api.setRepoRoot).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open board" }));
    expect(onDone).toHaveBeenCalledTimes(2);
  });

  it("chosen folder is saved immediately", async () => {
    dialog.pickFolder.mockResolvedValue("/Users/me/code");
    await setup();
    fill("https://jira.example", "tok");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    await waitFor(() =>
      expect(api.setRepoRoot).toHaveBeenCalledWith("/Users/me/code"),
    );
  });

  it("sends no token when none was typed", async () => {
    api.getSettings.mockResolvedValue({
      ...empty,
      jira_url: "https://old",
      has_token: true,
    });
    await setup();
    fill("https://new", "");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://new",
      undefined,
      false,
    );
  });

  it("asks for a token when the saved one is for another server", async () => {
    api.getSettings.mockResolvedValue({
      ...empty,
      jira_url: "https://old",
      has_token: true,
    });
    api.connectJira.mockRejectedValue({ code: "auth", message: "401" });
    await setup();
    fill("https://new", "");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText(
      "The saved token is for another server. Enter a token for this one.",
    );
    expect(document.activeElement).toBe(screen.getByLabelText("Token"));
    expect(screen.queryByText("Where are your repositories?")).toBeNull();
  });

  it("Connect with unchanged values still checks", async () => {
    api.getSettings.mockResolvedValue({
      ...empty,
      jira_url: "https://old",
      has_token: true,
    });
    await setup();
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://old",
      undefined,
      false,
    );
  });

  it("Connect re-runs a check that failed with the same values", async () => {
    api.connectJira.mockRejectedValueOnce({ code: "error", message: "nope" });
    await setup();
    fill("https://jira.example", "tok");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("nope");
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await screen.findByText("Where are your repositories?");
    expect(api.connectJira).toHaveBeenCalledTimes(2);
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://jira.example",
      "tok",
      false,
    );
  });
});
