import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";
import { pipeRun, researchRun } from "../../pipeline.fixture";

const api = vi.hoisted(() => ({
  setPipelineSettings: vi.fn(),
  pipelineScheme: vi.fn(),
  revmuxFound: vi.fn(),
}));
vi.mock("../../api", () => api);

import PipelineSection from "./PipelineSection";

const { scheme } = pipeRun();
const SAVED = {
  auto: true,
  tasks: 2,
  architects: 2,
  reviews: 1,
  review_tokens: 15,
};
let told: Settings["pipeline"];

function Screen({ active = true }) {
  const [settings, setSettings] = useState({ pipeline: SAVED } as Settings);
  told = settings.pipeline;
  return (
    <PipelineSection
      settings={settings}
      onChanged={(p) => setSettings((s) => ({ ...s, ...p }))}
      highlight={new Set()}
      active={active}
    />
  );
}

/** What the file of the steps says; those of an analytics task are built in. */
const ofCode = (told: unknown) =>
  api.pipelineScheme.mockImplementation(async (kind) =>
    kind === "analytics" ? { scheme: researchRun().scheme, error: null } : told,
  );

beforeEach(() => {
  api.setPipelineSettings.mockResolvedValue(undefined);
  ofCode({ scheme, error: null });
  api.revmuxFound.mockResolvedValue(true);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const open = async () => {
  const view = render(<Screen />);
  await act(async () => {});
  return view;
};
const limit = (name: string) =>
  screen.getByRole("textbox", { name }) as HTMLInputElement;
const type = (name: string, value: string) =>
  fireEvent.change(limit(name), { target: { value } });
const TOKENS = "Tokens for the reviews of a task, in millions";
const auto = () =>
  screen.getByRole("switch", { name: "Prepare solutions by itself" });

it("saves the toggle at once", async () => {
  await open();
  await act(async () => void fireEvent.click(auto()));
  expect(api.setPipelineSettings.mock.calls).toEqual([
    [{ ...SAVED, auto: false }],
  ]);
  expect(auto().getAttribute("aria-checked")).toBe("false");
  expect(told).toEqual({ ...SAVED, auto: false });
});

it("saves a limit on blur, once, and on Enter", async () => {
  await open();
  type("Tasks after approval", "3");
  expect(api.setPipelineSettings).not.toHaveBeenCalled();
  fireEvent.blur(limit("Tasks after approval"));
  await act(async () => {});
  fireEvent.blur(limit("Tasks after approval"));
  type("Architects and Analysts", "9");
  fireEvent.keyDown(limit("Architects and Analysts"), { key: "Enter" });
  await act(async () => {});
  expect(api.setPipelineSettings.mock.calls).toEqual([
    [{ auto: true, tasks: 3, architects: 2, reviews: 1, review_tokens: 15 }],
    [{ auto: true, tasks: 3, architects: 9, reviews: 1, review_tokens: 15 }],
  ]);
});

it("does not send a bad limit, says why and keeps it", async () => {
  await open();
  for (const bad of ["", "0", "10", "1.5", "two"]) {
    type("Architects and Analysts", bad);
    fireEvent.blur(limit("Architects and Analysts"));
    expect(limit("Architects and Analysts").value).toBe(bad);
    expect(limit("Architects and Analysts").getAttribute("aria-invalid")).toBe(
      "true",
    );
    expect(screen.getByText("Whole numbers from 1 to 9")).toBeTruthy();
  }
  expect(api.setPipelineSettings).not.toHaveBeenCalled();
  // The rest is saved with the last good one.
  await act(async () => void fireEvent.click(auto()));
  expect(api.setPipelineSettings).toHaveBeenLastCalledWith({
    ...SAVED,
    auto: false,
  });
  expect(limit("Architects and Analysts").value).toBe("two");
});

it("a failure is told, and the toggle shows what is saved", async () => {
  api.setPipelineSettings.mockRejectedValueOnce({
    code: "error",
    message: "no disk",
  });
  await open();
  await act(async () => void fireEvent.click(auto()));
  expect(screen.getByText("no disk")).toBeTruthy();
  expect(auto().getAttribute("aria-checked")).toBe("true");
  await act(async () => void fireEvent.click(auto()));
  expect(api.setPipelineSettings).toHaveBeenCalledTimes(2);
  expect(told.auto).toBe(false);
});

it("saves a typed limit when it is left without a blur", async () => {
  const view = await open();
  type("Architects and Analysts", "4");
  view.rerender(<Screen active={false} />);
  expect(api.setPipelineSettings).toHaveBeenLastCalledWith({
    ...SAVED,
    architects: 4,
  });
  await act(async () => {});
  view.rerender(<Screen />);
  type("Architects and Analysts", "5");
  view.unmount();
  expect(api.setPipelineSettings).toHaveBeenCalledTimes(2);
  await act(async () => {});
});

it("draws the scheme, not to be clicked", async () => {
  await open();
  expect(screen.getByText("Solution")).toBeTruthy();
  expect(screen.queryAllByRole("button")).toEqual([]);
  expect(screen.getByText("~/.jirmux/pipeline.toml")).toBeTruthy();
  expect(
    screen.getByText("Tasks already started keep their steps"),
  ).toBeTruthy();
});

it("draws the steps of an analytics task too", async () => {
  await open();
  screen.getByText("Steps of an analytics task");
  expect(screen.getByText("Research")).toBeTruthy();
});

it("shows the scheme's error with its step, and still draws it", async () => {
  ofCode({
    scheme,
    error: { step: "code", message: "there is no agent `bob`" },
  });
  await open();
  expect(screen.getByText("Step `code`: there is no agent `bob`")).toBeTruthy();
  expect(screen.getByText("Solution")).toBeTruthy();
});

it("a file that cannot be read shows its error alone", async () => {
  ofCode({
    scheme: null,
    error: { step: null, message: "expected `=`" },
  });
  await open();
  expect(screen.getByText("expected `=`")).toBeTruthy();
  expect(screen.queryByText("Solution")).toBeNull();
});

it("reads the scheme anew when it is shown again", async () => {
  const view = await open();
  view.rerender(<Screen active={false} />);
  ofCode({
    scheme: null,
    error: { step: null, message: "broken" },
  });
  view.rerender(<Screen />);
  expect(await screen.findByText("broken")).toBeTruthy();
});

it("a change of an agent without an answer does not stop the reading", async () => {
  vi.useFakeTimers();
  try {
    const { agentWrite } = await import("./agentWrites");
    const write = agentWrite(new Promise<void>(() => {}));
    const failed = expect(write).rejects.toMatchObject({
      message: expect.stringMatching(/^No answer/),
    });
    render(<Screen />);
    await act(() => vi.advanceTimersByTimeAsync(9_000));
    expect(api.pipelineScheme).not.toHaveBeenCalled();
    await act(() => vi.advanceTimersByTimeAsync(1_500));
    expect(screen.getByText("Solution")).toBeTruthy();
    await failed;
  } finally {
    vi.useRealTimers();
  }
});

it("reads the scheme again when the window gets the focus", async () => {
  await open();
  const reads = () =>
    api.pipelineScheme.mock.calls.filter(([kind]) => kind === "dev").length;
  const read = reads();
  await act(async () => void fireEvent.focus(window));
  expect(reads()).toBe(read + 1);
});

it("saves the limits of the reviews", async () => {
  await open();
  type("Reviews", "3");
  fireEvent.blur(limit("Reviews"));
  await act(async () => {});
  type(TOKENS, "120");
  fireEvent.blur(limit(TOKENS));
  await act(async () => {});
  expect(api.setPipelineSettings).toHaveBeenLastCalledWith({
    ...SAVED,
    reviews: 3,
    review_tokens: 120,
  });
  for (const bad of ["", "0", "1000", "1.5"]) {
    type(TOKENS, bad);
    fireEvent.blur(limit(TOKENS));
    expect(screen.getByText("Whole millions from 1 to 999")).toBeTruthy();
  }
  expect(api.setPipelineSettings).toHaveBeenCalledTimes(2);
});

it("tells whether revmux is there", async () => {
  await open();
  expect(screen.getByText("revmux: found")).toBeTruthy();
  cleanup();
  api.revmuxFound.mockResolvedValue(false);
  await open();
  expect(screen.getByText(/revmux: not found/)).toBeTruthy();
});
