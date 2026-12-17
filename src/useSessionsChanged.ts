import { onSessionsChanged } from "./api";
import { useTauriEvent } from "./useTauriEvent";

/** Calls `cb` on every `sessions-changed` event while the component is mounted. */
export function useSessionsChanged(cb: () => void): void {
  useTauriEvent<void>(onSessionsChanged, cb);
}
