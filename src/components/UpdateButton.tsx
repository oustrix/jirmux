import { formatVersion } from "../updater";
import type { useUpdater } from "../useUpdater";

type Updater = ReturnType<typeof useUpdater>;

export default function UpdateButton({ updater }: { updater: Updater }) {
  const { version, state } = updater;
  return (
    <>
      {version && <span className="version">{formatVersion(version)}</span>}
      {state.kind === "available" && (
        <button type="button" className="update" onClick={updater.install}>
          Обновить до {formatVersion(state.version)}
        </button>
      )}
      {state.kind === "downloading" && (
        <button type="button" className="update" disabled>
          Загрузка…{state.pct !== null ? ` ${state.pct}%` : ""}
        </button>
      )}
      {state.kind === "ready" && (
        <button type="button" className="update" onClick={updater.restart}>
          Перезапустить
        </button>
      )}
    </>
  );
}
