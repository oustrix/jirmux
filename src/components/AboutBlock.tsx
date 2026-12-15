import { formatVersion } from "../updater";
import type { useUpdater } from "../useUpdater";

type Updater = ReturnType<typeof useUpdater>;

export default function AboutBlock({ updater }: { updater: Updater }) {
  const { version, state } = updater;
  const busy =
    state.kind === "checking" ||
    state.kind === "downloading" ||
    state.kind === "ready";
  return (
    <div className="about">
      <span>About</span>
      <div className="about-row">
        <span className="version">
          {version ? formatVersion(version) : "—"}
        </span>
        <button type="button" onClick={updater.check} disabled={busy}>
          Check for updates
        </button>
      </div>
      <div className="about-status">
        {state.kind === "checking" && "Checking…"}
        {state.kind === "upToDate" && "You have the latest version"}
        {state.kind === "error" && (
          <span className="err-text">{state.message}</span>
        )}
        {state.kind === "available" && (
          <>
            {formatVersion(state.version)} available{" "}
            <button type="button" onClick={updater.install}>
              Update
            </button>
          </>
        )}
        {state.kind === "downloading" &&
          `Downloading…${state.pct !== null ? ` ${state.pct}%` : ""}`}
        {state.kind === "ready" && (
          <button type="button" onClick={updater.restart}>
            Restart
          </button>
        )}
      </div>
    </div>
  );
}
