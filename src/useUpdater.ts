import { useCallback, useEffect, useRef, useState } from "react";
import type { Update } from "@tauri-apps/plugin-updater";
import {
  appVersion,
  checkForUpdate,
  install as installUpdate,
  restart as restartApp,
  type UpdateState,
} from "./updater";

const kindOf = (r: { current: UpdateState }): UpdateState["kind"] =>
  r.current.kind;

const errMessage = (e: unknown): string =>
  e instanceof Error ? e.message : String(e);

export function useUpdater(intervalMs = 6 * 60 * 60 * 1000): {
  version: string | null;
  state: UpdateState;
  check: () => void;
  install: () => void;
  restart: () => void;
} {
  const [version, setVersion] = useState<string | null>(null);
  const [state, setStateRaw] = useState<UpdateState>({ kind: "idle" });
  const stateRef = useRef<UpdateState>(state);
  const updateRef = useRef<Update | null>(null);
  const checking = useRef(false);
  const alive = useRef(true);

  const setState = useCallback((s: UpdateState) => {
    stateRef.current = s;
    if (alive.current) setStateRaw(s);
  }, []);

  const run = useCallback(
    async (manual: boolean) => {
      const k = stateRef.current.kind;
      if (checking.current || k === "downloading" || k === "ready") return;
      checking.current = true;
      const prev = stateRef.current;
      if (manual) setState({ kind: "checking" });
      try {
        const u = await checkForUpdate();
        const now = kindOf(stateRef);
        if (now === "downloading" || now === "ready") {
          // the in-flight install owns updateRef; this result is not needed
          if (u && u !== updateRef.current) void u.close?.().catch(() => {});
          return;
        }
        if (u) {
          const old = updateRef.current;
          if (old && old.version === u.version) {
            void u.close?.().catch(() => {});
          } else {
            void old?.close?.().catch(() => {});
            updateRef.current = u;
          }
          setState({ kind: "available", version: u.version });
        } else if (manual) {
          setState({ kind: "upToDate" });
        } else {
          if (prev.kind === "available") {
            void updateRef.current?.close?.().catch(() => {});
            updateRef.current = null;
          }
          setState(prev.kind === "available" ? { kind: "idle" } : prev);
        }
      } catch (e) {
        const now = kindOf(stateRef);
        if (now === "downloading" || now === "ready") return;
        setState(manual ? { kind: "error", message: errMessage(e) } : prev);
      } finally {
        checking.current = false;
      }
    },
    [setState],
  );

  useEffect(() => {
    alive.current = true;
    appVersion()
      .then((v) => alive.current && setVersion(v))
      .catch(() => {});
    void run(false);
    const id = setInterval(() => void run(false), intervalMs);
    return () => {
      alive.current = false;
      clearInterval(id);
    };
  }, [run, intervalMs]);

  const install = useCallback(() => {
    const s = stateRef.current;
    const u = updateRef.current;
    if (s.kind !== "available" || !u) return;
    setState({ kind: "downloading", version: s.version, pct: null });
    installUpdate(u, (pct) =>
      setState({ kind: "downloading", version: s.version, pct }),
    ).then(
      () => setState({ kind: "ready", version: s.version }),
      (e) => setState({ kind: "error", message: errMessage(e) }),
    );
  }, [setState]);

  const restart = useCallback(() => {
    restartApp().catch((e) =>
      setState({ kind: "error", message: errMessage(e) }),
    );
  }, [setState]);

  return {
    version,
    state,
    check: () => void run(true),
    install,
    restart,
  };
}
