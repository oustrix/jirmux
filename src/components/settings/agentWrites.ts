import { useEffect } from "react";
import type { ApiError } from "../../errors";
import { usePoll } from "../../usePoll";
import { useVisible } from "../../useVisible";

/** Files may be changed by hand meanwhile. */
const FILES_MS = 5_000;
/** A write takes a moment; one without an answer must not stop the rest. */
const WAIT_MS = 10_000;
const NO_ANSWER: ApiError = {
  code: "error",
  message: "No answer for 10 seconds: it may not be saved",
};

/** The changes of agents on their way, also from a screen closed since. */
const going = new Set<Promise<void>>();
let begun = 0;

/** Remembers a command that changes an agent until it has ended. One that does
 * not answer in time fails; whatever it answers later is ignored. */
export function agentWrite<T>(answer: Promise<T>): Promise<T> {
  begun++;
  const told = new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(NO_ANSWER), WAIT_MS);
    answer.then(resolve, reject).finally(() => clearTimeout(timer));
  });
  const end: Promise<void> = told.then(
    () => void going.delete(end),
    () => void going.delete(end),
  );
  going.add(end);
  return told;
}

/** What `read` answers when no agent was changed while it read. */
async function afterAgentWrites<T>(read: () => Promise<T>): Promise<T> {
  for (;;) {
    await Promise.all(going);
    const before = begun;
    const answer = await read();
    if (before === begun) return answer;
  }
}

/** Reads files the user changes by hand too: every few seconds while `active`
 * and seen, and at once when the user comes back to the window. */
export function useAgentFiles<T>(read: () => Promise<T>, active: boolean) {
  const visible = useVisible();
  const poll = usePoll(() => afterAgentWrites(read), FILES_MS, {
    active: visible && active,
  });
  const { refresh } = poll;
  useEffect(() => {
    if (!active) return;
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [active, refresh]);
  return poll;
}
