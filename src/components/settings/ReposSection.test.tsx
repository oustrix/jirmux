import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ setRepoRoot: vi.fn() }));
const dialog = vi.hoisted(() => ({
  pickFolder: vi.fn(),
  homeDir: vi.fn(),
  tildify: (p: string, h: string) =>
    p.startsWith(`${h}/`) ? `~${p.slice(h.length)}` : p,
}));
vi.mock("../../api", () => api);
vi.mock("../../dialog", () => dialog);
vi.mock("./CodeIndexPanel", () => ({
  default: ({ root }: { root: string | null }) => <div>index panel {root}</div>,
}));

import ReposSection from "./ReposSection";

const settings = (root: string | null) =>
  ({
    jira_url: "",
    repo_root: root,
    has_token: false,
    jira_insecure_tls: false,
    bitbucket_url: "",
    bitbucket_insecure_tls: false,
    agent_env: [],
    status_order: [],
  }) as unknown as Settings;

const renderSection = (root: string | null, onChanged = vi.fn()) =>
  render(
    <ReposSection
      settings={settings(root)}
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );

beforeEach(() => {
  api.setRepoRoot.mockReset().mockResolvedValue(undefined);
  dialog.pickFolder.mockReset();
  dialog.homeDir.mockReset().mockResolvedValue("/Users/a");
});
afterEach(cleanup);

describe("ReposSection", () => {
  it("shows 'No folder selected' and a Choose… button when root is null", () => {
    renderSection(null);
    expect(screen.getByText("No folder selected")).toBeTruthy();
    expect(screen.getByText("Choose…")).toBeTruthy();
  });

  it("Change… replaces the root", async () => {
    dialog.pickFolder.mockResolvedValue("/Users/a/x/");
    const onChanged = vi.fn();
    renderSection("/Users/a/r", onChanged);
    expect(await screen.findByText("~/r")).toBeTruthy();
    fireEvent.click(screen.getByText("Change…"));
    await waitFor(() =>
      expect(api.setRepoRoot).toHaveBeenCalledWith("/Users/a/x"),
    );
    expect(await screen.findByText("~/x")).toBeTruthy();
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith({ repo_root: "/Users/a/x" }),
    );
  });

  it("cancelled picker changes nothing", async () => {
    dialog.pickFolder.mockResolvedValue(null);
    renderSection("/r");
    fireEvent.click(screen.getByText("Change…"));
    await waitFor(() => expect(dialog.pickFolder).toHaveBeenCalled());
    expect(api.setRepoRoot).not.toHaveBeenCalled();
  });

  it("picking the same folder saves nothing", async () => {
    dialog.pickFolder.mockResolvedValue("/r/");
    renderSection("/r");
    fireEvent.click(screen.getByText("Change…"));
    await waitFor(() => expect(dialog.pickFolder).toHaveBeenCalled());
    expect(api.setRepoRoot).not.toHaveBeenCalled();
  });

  it("shows the code index panel for the saved root", () => {
    renderSection("/r");
    expect(screen.getByText("index panel /r")).toBeTruthy();
  });

  it("picker failure shows in the save mark", async () => {
    dialog.pickFolder.mockRejectedValue(new Error("dialog broke"));
    renderSection("/r");
    fireEvent.click(screen.getByText("Change…"));
    expect(await screen.findByText("dialog broke")).toBeTruthy();
    expect(api.setRepoRoot).not.toHaveBeenCalled();
  });
});
