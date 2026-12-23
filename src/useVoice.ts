import { useCallback, useEffect, useRef, useState } from "react";
import { cancelVoice, startVoice, stopVoice } from "./api";
import { type ApiError, toApiError } from "./errors";

/** The backend records no longer either. */
const LIMIT_S = 300;

/** `starting` lasts while macOS asks for access to the microphone. */
export type VoiceState = "idle" | "starting" | "recording" | "recognising";

/** One recording, from the start to its text. */
interface Take {
  /** The backend's, once it records. */
  number?: number;
  stopped?: boolean;
}

/** Voice typing of one composer. `onSaid` gets the text. */
export function useVoice(issueKey: string, onSaid: (said: string) => void) {
  const [state, setState] = useState<VoiceState>("idle");
  const [seconds, setSeconds] = useState(0);
  const [problem, setProblem] = useState<ApiError | null>(null);
  // What answers of the backend are compared with: another take, or none,
  // means that theirs was cancelled.
  const current = useRef<Take | null>(null);
  const said = useRef(onSaid);
  said.current = onSaid;

  const end = useCallback((e?: unknown) => {
    current.current = null;
    setState("idle");
    if (e !== undefined) setProblem(toApiError(e));
  }, []);

  const cancel = useCallback(() => {
    const take = current.current;
    if (!take) return;
    end();
    // Without a number `start` cancels it, as soon as it is known.
    if (take.number !== undefined && !take.stopped)
      void cancelVoice(take.number).catch(() => {});
  }, [end]);

  const start = useCallback(async () => {
    if (current.current) return;
    const take: Take = {};
    current.current = take;
    setProblem(null);
    setSeconds(0);
    setState("starting");
    try {
      const number = await startVoice();
      if (current.current !== take) {
        await cancelVoice(number).catch(() => {});
        return;
      }
      take.number = number;
      setState("recording");
    } catch (e) {
      if (current.current === take) end(e);
    }
  }, [end]);

  const stop = useCallback(async () => {
    const take = current.current;
    if (!take || take.stopped) return;
    if (take.number === undefined) {
      cancel();
      return;
    }
    take.stopped = true;
    setState("recognising");
    try {
      const text = await stopVoice(take.number, issueKey);
      if (current.current !== take) return;
      if (text) {
        end();
        said.current(text);
      } else end({ code: "no_speech", message: "No speech heard" });
    } catch (e) {
      if (current.current === take) end(e);
    }
  }, [cancel, end, issueKey]);

  useEffect(() => cancel, [cancel]);

  useEffect(() => {
    if (state !== "recording") return;
    const began = Date.now();
    const timer = setInterval(() => {
      const passed = Math.floor((Date.now() - began) / 1000);
      setSeconds(passed);
      if (passed >= LIMIT_S) void stop();
    }, 250);
    return () => clearInterval(timer);
  }, [state, stop]);

  const active = state !== "idle";
  useEffect(() => {
    if (!active) return;
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // Only for the recording: not for the list of commands or the page.
      e.preventDefault();
      e.stopPropagation();
      cancel();
    };
    document.addEventListener("keydown", esc, true);
    return () => document.removeEventListener("keydown", esc, true);
  }, [active, cancel]);

  return {
    state,
    seconds,
    problem,
    dismiss: () => setProblem(null),
    start,
    stop,
    cancel,
  };
}
