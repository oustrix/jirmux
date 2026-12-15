import { formatVersion } from "../updater";
import type { useUpdater } from "../useUpdater";

type Updater = ReturnType<typeof useUpdater>;

export default function AboutBlock({ updater }: { updater: Updater }) {
  const { version, state } = updater;
  const busy = state.kind === "checking" || state.kind === "downloading" ||
    state.kind === "ready";
  return (
    <div className="about">
      <span>О приложении</span>
      <div className="about-row">
        <span className="version">{version ? formatVersion(version) : "—"}</span>
        <button type="button" onClick={updater.check} disabled={busy}>
          Проверить обновления
        </button>
      </div>
      <div className="about-status">
        {state.kind === "checking" && "Проверка…"}
        {state.kind === "upToDate" && "Установлена последняя версия"}
        {state.kind === "error" && (
          <span className="err-text">{state.message}</span>
        )}
        {state.kind === "available" && (
          <>
            Доступна {formatVersion(state.version)}{" "}
            <button type="button" onClick={updater.install}>
              Обновить
            </button>
          </>
        )}
        {state.kind === "downloading" &&
          `Загрузка…${state.pct !== null ? ` ${state.pct}%` : ""}`}
        {state.kind === "ready" && (
          <button type="button" onClick={updater.restart}>
            Перезапустить
          </button>
        )}
      </div>
    </div>
  );
}
