import { formatVersion } from "../updater";
import type { useUpdater } from "../useUpdater";
import ErrorDot from "./ErrorDot";

type Updater = ReturnType<typeof useUpdater>;

export default function UpdateButton({ updater }: { updater: Updater }) {
  const { state } = updater;
  return (
    <>
      {state.kind === "available" && (
        <button type="button" className="update" onClick={updater.install}>
          Update to {formatVersion(state.version)}
        </button>
      )}
      {state.kind === "downloading" && (
        <button type="button" className="update" disabled>
          Downloading…{state.pct !== null ? ` ${state.pct}%` : ""}
        </button>
      )}
      {state.kind === "error" && (
        <>
          <ErrorDot message={state.message} />
          <button type="button" onClick={updater.check}>
            Retry
          </button>
        </>
      )}
      {state.kind === "ready" && (
        <button type="button" className="update" onClick={updater.restart}>
          Restart
        </button>
      )}
    </>
  );
}
