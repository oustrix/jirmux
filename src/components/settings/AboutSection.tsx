import { formatVersion } from "../../updater";
import type { useUpdater } from "../../useUpdater";
import { Group, Row } from "./ui";

type Updater = ReturnType<typeof useUpdater>;

export default function AboutSection({
  updater,
  highlight,
}: {
  updater: Updater;
  highlight: Set<string>;
}) {
  const { version, state } = updater;
  const busy =
    state.kind === "checking" ||
    state.kind === "downloading" ||
    state.kind === "ready";
  return (
    <Group>
      <Row id="about.version" label="Version" highlight={highlight}>
        <span className="version">
          {version ? formatVersion(version) : "—"}
        </span>
        <button type="button" onClick={updater.check} disabled={busy}>
          Check for updates
        </button>
      </Row>
      <Row id="about.status" label="Status" highlight={highlight}>
        <span className="about-status">
          {state.kind === "idle" && "—"}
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
        </span>
      </Row>
    </Group>
  );
}
