import { homeDir as pathHomeDir } from "@tauri-apps/api/path";
import { open } from "@tauri-apps/plugin-dialog";

let home: Promise<string> | undefined;

/** The home directory, asked for once: it does not change while running. */
export const homeDir = () =>
  (home ??= pathHomeDir().catch((e) => {
    home = undefined;
    throw e;
  }));

export async function pickFolder(): Promise<string | null> {
  return open({ directory: true, multiple: false });
}

export function tildify(path: string, home: string): string {
  if (path === home) return "~";
  return path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
}
