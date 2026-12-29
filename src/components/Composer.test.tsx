import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { VoiceModel, VoiceTake } from "../api";
import { snapshot } from "../chat.fixture";
import { forgetKept } from "../useKept";

const api = vi.hoisted(() => ({
  startVoice: vi.fn(),
  stopVoice: vi.fn(),
  cancelVoice: vi.fn(),
  getVoiceModel: vi.fn(),
  downloadVoiceModel: vi.fn(),
  cancelVoiceDownload: vi.fn(),
  onVoiceModel: vi.fn(),
  openMicrophoneSettings: vi.fn(),
}));
vi.mock("../api", () => api);

import Composer from "./Composer";

let modelChanged: (m: VoiceModel) => void;
const onSend = vi.fn();

beforeEach(() => {
  vi.useFakeTimers();
  forgetKept();
  for (const f of Object.values(api))
    f.mockReset().mockResolvedValue(undefined);
  onSend.mockReset().mockResolvedValue(true);
  api.startVoice.mockResolvedValue({ number: 7, limit_s: 300 });
  api.stopVoice.mockResolvedValue("said this");
  api.getVoiceModel.mockResolvedValue({
    state: "missing",
    total: 1_081_140_203,
    error: null,
  });
  api.onVoiceModel.mockImplementation(async (cb) => {
    modelChanged = cb;
    return () => {};
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const composer = (disabled = false) => (
  <Composer
    chatId="c1"
    issueKey="ABC-1"
    meta={snapshot().meta}
    disabled={disabled}
    autoFocus
    onSend={onSend}
    onTakeBack={vi.fn()}
    onSendHeld={vi.fn()}
    onStop={vi.fn()}
    onMode={vi.fn()}
    info={null}
    infoError={null}
    onSlash={vi.fn()}
    onModel={vi.fn()}
  />
);
const show = () => render(composer());

const box = () => screen.getByLabelText<HTMLTextAreaElement>("Message");
const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const type = (value: string) => {
  fireEvent.change(box(), { target: { value } });
  box().setSelectionRange(value.length, value.length);
};
const SPACE = { key: " ", code: "Space" };
/** As a browser does it: the space is typed unless the key is refused. */
const press = (over = {}) => {
  if (!fireEvent.keyDown(box(), { ...SPACE, ...over })) return;
  const { value, selectionStart, selectionEnd } = box();
  fireEvent.change(box(), {
    target: {
      value: `${value.slice(0, selectionStart)} ${value.slice(selectionEnd)}`,
    },
  });
  box().setSelectionRange(selectionStart + 1, selectionStart + 1);
};
const release = async () => {
  fireEvent.keyUp(box(), SPACE);
  await wait(0);
};
const hold = async () => {
  press();
  await wait(400);
  press({ repeat: true });
};

describe("holding Space", () => {
  it("a short press is a space", async () => {
    show();
    type("a");
    press();
    await wait(399);
    await release();
    await wait(1000);
    expect(box().value).toBe("a ");
    expect(api.startVoice).not.toHaveBeenCalled();
  });

  it("puts what was said where the caret is, and does not send it", async () => {
    show();
    type("Fix it");
    box().setSelectionRange(3, 3);
    await hold();
    expect(box().value).toBe("Fix it");
    expect(screen.getByRole("status").textContent).toContain("0:00");
    await wait(2000);
    expect(screen.getByRole("status").textContent).toContain("0:02");
    await release();
    expect(api.stopVoice).toHaveBeenCalledWith(7, "ABC-1");
    expect(box().value).toBe("Fix said this it");
    expect(box().selectionStart).toBe("Fix said this".length);
    expect(onSend).not.toHaveBeenCalled();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("gives a replaced selection back", async () => {
    show();
    type("keep this");
    box().setSelectionRange(5, 9);
    press();
    expect(box().value).toBe("keep  ");
    await wait(400);
    expect(box().value).toBe("keep this");
    expect([box().selectionStart, box().selectionEnd]).toEqual([5, 9]);
  });

  it("takes back the period macOS makes of two spaces", async () => {
    show();
    type("Fix it ");
    fireEvent.keyDown(box(), SPACE);
    type("Fix it. ");
    await wait(400);
    expect(box().value).toBe("Fix it ");
    await release();
    expect(box().value).toBe("Fix it said this");
  });

  it("another key before Space is up is quick typing", async () => {
    show();
    type("a");
    press();
    fireEvent.keyDown(box(), { key: "b", code: "KeyB" });
    type("a b");
    await wait(1000);
    await release();
    expect(box().value).toBe("a b");
    expect(api.startVoice).not.toHaveBeenCalled();
  });

  it("let go while macOS still asks for access, nothing is left recording", async () => {
    let started: (t: VoiceTake) => void = () => {};
    api.startVoice.mockReturnValue(
      new Promise((r) => {
        started = r;
      }),
    );
    show();
    await hold();
    await release();
    expect(screen.queryByRole("status")).toBeNull();
    expect(api.cancelVoice).not.toHaveBeenCalled();
    await act(async () => started({ number: 9, limit_s: 300 }));
    expect(api.cancelVoice).toHaveBeenCalledWith(9);
    expect(api.stopVoice).not.toHaveBeenCalled();
  });

  it("keeps a message that comes back refused meanwhile", async () => {
    let refused: (taken: boolean) => void = () => {};
    onSend.mockReturnValue(
      new Promise((r) => {
        refused = r;
      }),
    );
    show();
    type("Fix it");
    fireEvent.keyDown(box(), { key: "Enter", code: "Enter" });
    expect(box().value).toBe("");
    press();
    await act(async () => refused(false));
    await wait(400);
    expect(box().value).toBe("Fix it");
    expect(api.startVoice).toHaveBeenCalledOnce();
  });

  it("ends with its text when the field is disabled under the key", async () => {
    const { rerender } = show();
    await hold();
    rerender(composer(true));
    await wait(0);
    expect(api.stopVoice).toHaveBeenCalledOnce();
    expect(box().value).toBe("said this");
  });

  it("a field disabled before the 400 ms does not record", async () => {
    const { rerender } = show();
    press();
    rerender(composer(true));
    await wait(1000);
    expect(api.startVoice).not.toHaveBeenCalled();
  });

  it("losing the focus cancels, as no keyup comes", async () => {
    show();
    await hold();
    fireEvent.blur(box());
    expect(api.cancelVoice).toHaveBeenCalledWith(7);
    await release();
    expect(api.stopVoice).not.toHaveBeenCalled();
    expect(box().value).toBe("");
  });
});

describe("the microphone button", () => {
  it("records until the next click; the message cannot be sent meanwhile", async () => {
    show();
    type("Fix");
    fireEvent.click(button("Voice typing"));
    await wait(0);
    fireEvent.blur(box());
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(button("Send").disabled).toBe(true);
    expect(onSend).not.toHaveBeenCalled();
    fireEvent.click(button("Stop recording"));
    await wait(0);
    expect(box().value).toBe("Fix said this");
    expect(button("Send").disabled).toBe(false);
  });

  it("can be stopped in a chat that became read only", async () => {
    const { rerender } = show();
    fireEvent.click(button("Voice typing"));
    await wait(0);
    rerender(composer(true));
    fireEvent.click(button("Stop recording"));
    await wait(0);
    expect(box().value).toBe("said this");
    expect(button("Voice typing").disabled).toBe(true);
  });

  it("has the caret in the message, also when it was elsewhere", async () => {
    show();
    act(() => box().blur());
    fireEvent.click(button("Voice typing"));
    await wait(0);
    expect(document.activeElement).toBe(box());
  });

  it("stops by itself after five minutes", async () => {
    show();
    fireEvent.click(button("Voice typing"));
    await wait(0);
    await wait(299_000);
    expect(api.stopVoice).not.toHaveBeenCalled();
    await wait(1500);
    expect(api.stopVoice).toHaveBeenCalledOnce();
    expect(box().value).toBe("said this");
  });

  it("Escape cancels the recording and nothing else", async () => {
    show();
    fireEvent.click(button("Voice typing"));
    await wait(0);
    const outside = vi.fn();
    window.addEventListener("keydown", outside);
    fireEvent.keyDown(box(), { key: "Escape" });
    window.removeEventListener("keydown", outside);
    expect(outside).not.toHaveBeenCalled();
    expect(api.cancelVoice).toHaveBeenCalledWith(7);
    expect(button("Voice typing").disabled).toBe(false);
  });

  it("what is recognised after leaving goes nowhere", async () => {
    let recognised: (s: string) => void = () => {};
    api.stopVoice.mockReturnValue(
      new Promise((r) => {
        recognised = r;
      }),
    );
    const { unmount } = show();
    fireEvent.click(button("Voice typing"));
    await wait(0);
    fireEvent.click(button("Stop recording"));
    unmount();
    await act(async () => recognised("too late"));
    show();
    expect(box().value).toBe("");
  });

  it("leaving ends the recording", async () => {
    const { unmount } = show();
    fireEvent.click(button("Voice typing"));
    await wait(0);
    unmount();
    expect(api.cancelVoice).toHaveBeenCalledWith(7);
  });
});

describe("when nothing was typed", () => {
  const fail = async (code: string, message = code) => {
    api.startVoice.mockRejectedValue({ code, message });
    show();
    type("Fix");
    fireEvent.click(button("Voice typing"));
    await wait(0);
    expect(box().value).toBe("Fix");
  };

  it("says that there was no speech", async () => {
    api.stopVoice.mockRejectedValue({
      code: "no_speech",
      message: "No speech heard",
    });
    show();
    type("Fix");
    await hold();
    await release();
    expect(screen.getByRole("alert").textContent).toContain("No speech heard");
    expect(box().value).toBe("Fix");
    fireEvent.click(button("Dismiss"));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows the way to the settings of the microphone", async () => {
    await fail("no_mic_access", "No access");
    fireEvent.click(button("Open System Settings"));
    expect(api.openMicrophoneSettings).toHaveBeenCalledOnce();
  });

  it("offers the model, and tells how its download goes", async () => {
    await fail("no_model");
    expect(screen.getByText(/speech model of 1\.1 GB/)).toBeTruthy();
    expect(api.downloadVoiceModel).not.toHaveBeenCalled();
    fireEvent.click(button("Download"));
    act(() => modelChanged({ state: "downloading", done: 30, total: 120 }));
    expect(screen.getByRole("status").textContent).toContain("25%");
    fireEvent.click(button("Cancel"));
    expect(api.cancelVoiceDownload).toHaveBeenCalledOnce();

    act(() =>
      modelChanged({ state: "missing", total: 120, error: "Offline." }),
    );
    expect(screen.getByText("Offline.")).toBeTruthy();
    fireEvent.click(button("Download"));
    act(() => modelChanged({ state: "ready" }));
    fireEvent.click(button("OK"));
    expect(screen.queryByRole("status")).toBeNull();
  });
});
