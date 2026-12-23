import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";
import { forgetKept } from "../../useKept";

const api = vi.hoisted(() => ({
  connectBitbucket: vi.fn(),
  disconnectBitbucket: vi.fn(),
  getSettings: vi.fn(),
}));
vi.mock("../../api", () => api);

import BitbucketSection from "./BitbucketSection";

const onChanged = vi.fn();
const show = (url = "", insecure = false) =>
  render(
    <BitbucketSection
      settings={
        { bitbucket_url: url, bitbucket_insecure_tls: insecure } as Settings
      }
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });

const stored = (url = "") =>
  api.getSettings.mockResolvedValue({
    bitbucket_url: url,
    bitbucket_insecure_tls: false,
  });

beforeEach(() => {
  api.connectBitbucket.mockResolvedValue(undefined);
  api.disconnectBitbucket.mockResolvedValue(undefined);
  stored();
});
afterEach(() => {
  cleanup();
  forgetKept();
  vi.resetAllMocks();
});

it("saves only on Connect and forgets the typed token", async () => {
  show();
  expect(screen.getByText("Not connected")).toBeTruthy();
  type("Bitbucket URL", " https://git.example/ ");
  expect(button("Connect").disabled).toBe(true);
  type("Bitbucket token", " secret ");
  expect(api.connectBitbucket).not.toHaveBeenCalled();
  stored("https://git.example");
  fireEvent.click(button("Connect"));
  await waitFor(() =>
    expect(onChanged).toHaveBeenCalledWith({
      bitbucket_url: "https://git.example",
      bitbucket_insecure_tls: false,
    }),
  );
  expect(api.connectBitbucket).toHaveBeenCalledWith(
    "https://git.example",
    "secret",
    false,
  );
  await waitFor(() =>
    expect(
      screen.getByLabelText<HTMLInputElement>("Bitbucket token").value,
    ).toBe(""),
  );
});

it("tells why the server was not connected", async () => {
  api.connectBitbucket.mockRejectedValue({ code: "auth", message: "No way" });
  show("https://git.example");
  fireEvent.click(button("Connect"));
  expect(await screen.findByText("No way")).toBeTruthy();
  expect(screen.getByDisplayValue("https://git.example")).toBeTruthy();
});

it("shows how a check ended after the settings were closed", async () => {
  let end = () => {};
  api.connectBitbucket.mockReturnValue(
    new Promise<void>((resolve) => {
      end = resolve;
    }),
  );
  const { unmount } = show("https://git.example");
  fireEvent.click(button("Connect"));
  unmount();
  show();
  expect(screen.getByText("Checking…")).toBeTruthy();
  stored("https://git.example");
  end();
  await waitFor(() =>
    expect(onChanged).toHaveBeenCalledWith({
      bitbucket_url: "https://git.example",
      bitbucket_insecure_tls: false,
    }),
  );
});

it("wants a new token for another address", () => {
  show("https://git.example");
  expect(button("Connect").disabled).toBe(false);
  type("Bitbucket URL", "https://other.example");
  expect(button("Connect").disabled).toBe(true);
});

it("disconnects", async () => {
  show("https://git.example", true);
  fireEvent.click(button("Disconnect"));
  await waitFor(() =>
    expect(onChanged).toHaveBeenCalledWith({
      bitbucket_url: "",
      bitbucket_insecure_tls: false,
    }),
  );
});
