import { useSyncExternalStore } from "react";

const subscribe = (cb: () => void) => {
  document.addEventListener("visibilitychange", cb);
  return () => document.removeEventListener("visibilitychange", cb);
};

/** Whether the window can be seen: not minimized or fully covered. */
export const useVisible = () =>
  useSyncExternalStore(subscribe, () => document.visibilityState === "visible");
