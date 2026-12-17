import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ setRepoRoots: vi.fn() }));
const dialog = vi.hoisted(() => ({
  pickFolder: vi.fn(),
  homeDir: vi.fn(),
  tildify: (p: string, h: string) =>
    p.startsWith(`${h}/`) ? `~${p.slice(h.length)}` : p,
}));
vi.mock("../../api", () => api);
vi.mock("../../dialog", () => dialog);

import ReposSection from "./ReposSection";

const settings = (roots: string[]) =>
  ({
    jira_url: "",
    repo_roots: roots,
    has_token: false,
    jira_insecure_tls: false,
    agent_env: [],
    status_order: [],
  }) as unknown as Settings;

const renderSection = (roots: string[], onChanged = vi.fn()) =>
  render(
    <ReposSection
      settings={settings(roots)}
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );

beforeEach(() => {
  api.setRepoRoots.mockReset().mockResolvedValue(undefined);
  dialog.pickFolder.mockReset();
  dialog.homeDir.mockReset().mockResolvedValue("/Users/a");
});
afterEach(cleanup);

describe("ReposSection", () => {
  it("adds a picked folder", async () => {
    dialog.pickFolder.mockResolvedValue("/Users/a/x");
    const onChanged = vi.fn();
    renderSection(["/r"], onChanged);
    fireEvent.click(screen.getByText("+ Add folder…"));
    await waitFor(() =>
      expect(api.setRepoRoots).toHaveBeenCalledWith(["/r", "/Users/a/x"]),
    );
    expect(await screen.findByText("~/x")).toBeTruthy();
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith(
        expect.objectContaining({ repo_roots: ["/r", "/Users/a/x"] }),
      ),
    );
  });

  it("cancel adds nothing", async () => {
    dialog.pickFolder.mockResolvedValue(null);
    renderSection(["/r"]);
    fireEvent.click(screen.getByText("+ Add folder…"));
    await waitFor(() => expect(dialog.pickFolder).toHaveBeenCalled());
    expect(api.setRepoRoots).not.toHaveBeenCalled();
  });

  it("duplicate pick is ignored", async () => {
    dialog.pickFolder.mockResolvedValue("/r");
    renderSection(["/r"]);
    fireEvent.click(screen.getByText("+ Add folder…"));
    await waitFor(() => expect(dialog.pickFolder).toHaveBeenCalled());
    expect(api.setRepoRoots).not.toHaveBeenCalled();
  });

  it("remove sends the rest", async () => {
    renderSection(["/r", "/s"]);
    fireEvent.click(screen.getByLabelText("Remove /r"));
    await waitFor(() => expect(api.setRepoRoots).toHaveBeenCalledWith(["/s"]));
  });

  it("shows a picker failure and saves nothing", async () => {
    dialog.pickFolder.mockRejectedValue(new Error("dialog broke"));
    renderSection(["/r"]);
    fireEvent.click(screen.getByText("+ Add folder…"));
    expect(await screen.findByText("dialog broke")).toBeTruthy();
    expect(api.setRepoRoots).not.toHaveBeenCalled();
  });

  it("treats a trailing slash as a duplicate", async () => {
    dialog.pickFolder.mockResolvedValue("/r/");
    renderSection(["/r"]);
    fireEvent.click(screen.getByText("+ Add folder…"));
    await waitFor(() => expect(dialog.pickFolder).toHaveBeenCalled());
    expect(api.setRepoRoots).not.toHaveBeenCalled();
  });
});
