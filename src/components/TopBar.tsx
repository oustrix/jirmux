import { createContext, useContext } from "react";
import { updatedAt } from "../time";
import type { useUpdater } from "../useUpdater";
import ChatSwitcher from "./ChatSwitcher";
import ErrorDot from "./ErrorDot";
import UpdateButton from "./UpdateButton";

export type View = "inbox" | "board" | "planning";

/** How many tasks hold work until the user acts; given by `App`. */
export const Waiting = createContext(0);

interface Props {
  title: string;
  view: View;
  onView: (v: View) => void;
  error: string | null;
  lastOk: Date | null;
  updater: ReturnType<typeof useUpdater>;
}

export const VIEWS: { id: View; label: string }[] = [
  { id: "inbox", label: "Inbox" },
  { id: "board", label: "Board" },
  { id: "planning", label: "Planning" },
];

/** The header of the Inbox, the board and planning: sprint, view switch, poll state. */
export default function TopBar(p: Props) {
  const waiting = useContext(Waiting);
  return (
    <header className="topbar">
      <div className="topbar-left">
        <h1>{p.title}</h1>
        <div className="seg">
          {VIEWS.map((v) => (
            <button
              key={v.id}
              type="button"
              className={p.view === v.id ? "on" : undefined}
              aria-pressed={p.view === v.id}
              onClick={() => p.onView(v.id)}
            >
              {v.label}
              {v.id === "inbox" && waiting > 0 && (
                <span className="inbox-count" title="Waiting for you">
                  {waiting}
                </span>
              )}
            </button>
          ))}
        </div>
      </div>
      <div className="topbar-right">
        {p.error && <ErrorDot message={p.error} />}
        {p.lastOk && (
          <span className="updated">updated {updatedAt(p.lastOk)}</span>
        )}
        <ChatSwitcher />
        <UpdateButton updater={p.updater} />
      </div>
    </header>
  );
}
