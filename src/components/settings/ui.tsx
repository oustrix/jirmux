import type { ReactNode } from "react";
import type { Settings } from "../../bindings/Settings";
import type { SaveStatus } from "../../useSerialSave";

export type SectionProps = {
  settings: Settings;
  /** Merges the fields a section saved into the screen's copy. */
  onChanged: (patch: Partial<Settings>) => void;
  highlight: Set<string>;
};

/** For a section that reads files, or has text to save when it is left. */
export type PaneProps = SectionProps & {
  /** It is the one on screen. */
  active: boolean;
};

export function Group({
  children,
  footer,
}: {
  children: ReactNode;
  footer?: ReactNode;
}) {
  return (
    <>
      <div className="st-group">{children}</div>
      {footer && <div className="st-foot">{footer}</div>}
    </>
  );
}

export function Row({
  id,
  label,
  hint,
  children,
  highlight,
}: {
  id: string;
  label: string;
  hint?: ReactNode;
  children?: ReactNode;
  highlight?: Set<string>;
}) {
  return (
    <div
      className={`st-row${highlight?.has(id) ? " st-hit" : ""}`}
      data-row={id}
    >
      <div className="st-lbl">
        {label}
        {hint && <div className="st-hint">{hint}</div>}
      </div>
      <div className="st-ctl">{children}</div>
    </div>
  );
}

export function Toggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`st-toggle${checked ? " on" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="st-knob" />
    </button>
  );
}

/** Save state of a section; `error` (e.g. a local failure) wins over it. */
export function SaveMark({
  status,
  message,
  error,
}: {
  status: SaveStatus;
  message?: string;
  error?: string | null;
}) {
  if (error) return <span className="st-save err-text">{error}</span>;
  if (status === "saving") return <span className="st-save">Saving…</span>;
  if (status === "saved") return <span className="st-save">Saved</span>;
  if (status === "error")
    return <span className="st-save err-text">{message ?? "Save failed"}</span>;
  return null;
}
