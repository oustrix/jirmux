import { getVersion } from "@tauri-apps/api/app";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";

export type UpdateState =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "upToDate" }
  | { kind: "available"; version: string }
  | { kind: "downloading"; version: string; pct: number | null }
  | { kind: "ready"; version: string }
  | { kind: "error"; message: string };

export function formatVersion(v: string): string {
  return v.startsWith("v") ? v : `v${v}`;
}

export async function checkForUpdate(): Promise<Update | null> {
  return check();
}

export async function install(
  update: Update,
  onProgress: (pct: number | null) => void,
): Promise<void> {
  let total: number | null = null;
  let done = 0;
  await update.downloadAndInstall((event) => {
    if (event.event === "Started") {
      total = event.data.contentLength ?? null;
      done = 0;
      onProgress(total ? 0 : null);
    } else if (event.event === "Progress") {
      done += event.data.chunkLength;
      onProgress(
        total ? Math.min(100, Math.round((done / total) * 100)) : null,
      );
    } else {
      onProgress(total ? 100 : null);
    }
  });
}

export async function restart(): Promise<void> {
  await relaunch();
}

export async function appVersion(): Promise<string> {
  return getVersion();
}
