import { useEffect } from "react";
import { watchChat } from "./api";

// One after another: the last call must be the last to arrive.
let sent: Promise<unknown> = Promise.resolve();
const watch = (id: string | null) => {
  sent = sent.then(() => watchChat(id)).catch(() => {});
};

/** Tells the backend that the user sees the chat: it is mounted, and the
 * window has the focus. */
export function useWatched(id: string): void {
  useEffect(() => {
    const seen = () => watch(id);
    const away = () => watch(null);
    if (document.hasFocus()) seen();
    window.addEventListener("focus", seen);
    window.addEventListener("blur", away);
    return () => {
      window.removeEventListener("focus", seen);
      window.removeEventListener("blur", away);
      away();
    };
  }, [id]);
}
