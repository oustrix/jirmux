import { updatedAt } from "../time";
import type { useUpdater } from "../useUpdater";
import ChatSwitcher from "./ChatSwitcher";
import ErrorDot from "./ErrorDot";
import UpdateButton from "./UpdateButton";

export type View = "board" | "planning";

interface Props {
  title: string;
  view: View;
  onView: (v: View) => void;
  error: string | null;
  lastOk: Date | null;
  updater: ReturnType<typeof useUpdater>;
}

const VIEWS: { id: View; label: string }[] = [
  { id: "board", label: "Board" },
  { id: "planning", label: "Planning" },
];

/** The board's and planning's header: sprint, view switch, poll state. */
export default function TopBar(p: Props) {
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
