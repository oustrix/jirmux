import { Menu } from "@tauri-apps/api/menu";
import { homeDir as pathHomeDir } from "@tauri-apps/api/path";
import { ask, open } from "@tauri-apps/plugin-dialog";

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

// Made once: Tauri keeps every menu until it is closed, and closing one right
// after its popup could lose the click.
let chatMenu: Promise<Menu> | undefined;
let onDelete = () => {};

/** The native menu of a chat in the list, at the pointer. */
export async function showChatMenu(del: () => void): Promise<void> {
  onDelete = del;
  chatMenu ??= Menu.new({
    items: [
      { id: "chat-delete", text: "Delete Chat", action: () => onDelete() },
    ],
  }).catch((e) => {
    chatMenu = undefined;
    throw e;
  });
  await (await chatMenu).popup();
}

/** Asks before a chat is deleted; true when the user agreed. `running`: it
 * has a process, which the delete ends. */
export function confirmDeleteChat(
  title: string,
  running: boolean,
): Promise<boolean> {
  const stops = running
    ? " Claude Code is stopped here, with anything it still runs in the background."
    : "";
  return ask(
    `"${title}" disappears from jirmux. Claude Code keeps its transcript: claude --resume still finds it.${stops}`,
    {
      title: "Delete this chat?",
      kind: "warning",
      okLabel: "Delete",
      cancelLabel: "Cancel",
    },
  );
}

/** Asks before the pipeline of a task is closed. */
export const confirmClosePipeline = (key: string): Promise<boolean> =>
  ask(
    "Its agents stop, with anything they still run in the background. Their chats, the worktrees and the code stay. No pipeline starts by itself for this task again: Start begins a new one.",
    {
      title: `Close the pipeline of ${key}?`,
      kind: "warning",
      okLabel: "Close",
      cancelLabel: "Cancel",
    },
  );

/** Asks before a built-in agent gets back what jirmux came with. */
export const confirmResetAgent = (name: string): Promise<boolean> =>
  ask("What you changed in it is lost.", {
    title: `Reset "${name}"?`,
    kind: "warning",
    okLabel: "Reset",
    cancelLabel: "Cancel",
  });

/** Asks before the file of the user's own agent is deleted. */
export const confirmDeleteAgent = (name: string): Promise<boolean> =>
  ask("Its prompt cannot be brought back.", {
    title: `Delete "${name}"?`,
    kind: "warning",
    okLabel: "Delete",
    cancelLabel: "Cancel",
  });

/** Asks before the comments of a review are deleted. */
export const confirmDeleteComments = (count: number): Promise<boolean> =>
  ask("They were not sent to a chat and cannot be brought back.", {
    title: count === 1 ? "Delete the comment?" : `Delete ${count} comments?`,
    kind: "warning",
    okLabel: "Delete",
    cancelLabel: "Cancel",
  });
