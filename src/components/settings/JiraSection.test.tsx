import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ connectJira: vi.fn() }));
vi.mock("../../api", () => api);

import JiraSection from "./JiraSection";

const saved: Settings = {
  jira_url: "https://old",
  repo_roots: [],
  has_token: true,
  jira_insecure_tls: false,
  agent_env: [],
  status_order: [],
  default_status_order: [],
};

const onChanged = vi.fn();

function setup(settings: Settings = saved) {
  return render(
    <JiraSection
      settings={settings}
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );
}

const urlInput = () => screen.getByLabelText("Server URL") as HTMLInputElement;

async function changeUrl(v: string) {
  fireEvent.change(urlInput(), { target: { value: v } });
  await act(async () => {
    fireEvent.blur(urlInput());
  });
}

beforeEach(() => {
  api.connectJira.mockReset().mockResolvedValue(undefined);
  onChanged.mockReset();
});
afterEach(cleanup);

describe("JiraSection", () => {
  it("applies url on blur with saved token", async () => {
    setup();
    await changeUrl("https://new");
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://new",
      undefined,
      false,
    );
    await waitFor(() =>
      expect(onChanged).toHaveBeenCalledWith({
        ...saved,
        jira_url: "https://new",
        jira_insecure_tls: false,
        has_token: true,
      }),
    );
    expect(screen.getByText("Connected")).toBeTruthy();
  });

  it("does not call connectJira when nothing changed", async () => {
    setup();
    await act(async () => {
      fireEvent.blur(urlInput());
    });
    expect(api.connectJira).not.toHaveBeenCalled();
  });

  it("toggle applies immediately with draft url", async () => {
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://draft" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("switch"));
    });
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://draft",
      undefined,
      true,
    );
  });

  it("auth after url change opens token field", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "auth",
      message: "HTTP 401",
    });
    const { container } = setup();
    await changeUrl("https://new");
    expect(
      await screen.findByText(
        "This server rejected the saved token. Enter a token for it.",
      ),
    ).toBeTruthy();
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    expect(document.activeElement).toBe(token);
    expect(container.querySelector(".err-text")).toBeNull();
    fireEvent.change(token, { target: { value: "tok" } });
    await act(async () => {
      fireEvent.blur(token);
    });
    expect(api.connectJira).toHaveBeenLastCalledWith(
      "https://new",
      "tok",
      false,
    );
  });

  it("failure keeps draft and offers Revert", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "error",
      message: "Jira: HTTP 500",
    });
    setup();
    await changeUrl("https://new");
    expect(await screen.findByText("Jira: HTTP 500")).toBeTruthy();
    expect(urlInput().value).toBe("https://new");
    expect(onChanged).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Revert" }));
    expect(urlInput().value).toBe("https://old");
    expect(screen.queryByText("Jira: HTTP 500")).toBeNull();
  });

  it("tls error offers the toggle", async () => {
    api.connectJira.mockRejectedValueOnce({
      code: "tls",
      message: "certificate",
    });
    setup();
    await changeUrl("https://new");
    expect(
      await screen.findByText(/Insecure: the connection to Jira/),
    ).toBeTruthy();
    expect(screen.getByRole("switch")).toBeTruthy();
  });

  it("Test re-checks saved values", async () => {
    setup();
    fireEvent.change(urlInput(), { target: { value: "https://draft" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Test" }));
    });
    expect(api.connectJira).toHaveBeenCalledWith(
      "https://old",
      undefined,
      false,
    );
    expect(await screen.findByText("Connected")).toBeTruthy();
  });

  it("Replace… reveals token field", () => {
    setup();
    expect(screen.queryByLabelText("Token")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Replace…" }));
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    expect(token.placeholder).toBe("Stored in Keychain");
  });

  it("asks for a token locally when none is saved", async () => {
    setup({ ...saved, has_token: false, jira_url: "" });
    await changeUrl("https://new");
    expect(api.connectJira).not.toHaveBeenCalled();
    expect(await screen.findByText("Enter a token (PAT)")).toBeTruthy();
  });

  it("rejects a url without scheme locally", async () => {
    setup();
    await changeUrl("jira.example.com");
    expect(api.connectJira).not.toHaveBeenCalled();
    expect(
      await screen.findByText("Jira URL must start with http:// or https://"),
    ).toBeTruthy();
  });
});
