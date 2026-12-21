import { useState } from "react";
import { addDayOff, type DayOff, removeDayOff } from "../api";
import { toApiError } from "../errors";
import { fmtRange } from "../planningFormat";

interface Props {
  /** Days off that overlap the sprint. */
  daysOff: DayOff[];
  /** Called with all days off after one was added or removed. */
  onChanged: (days: DayOff[]) => void;
}

export default function DaysOffPanel({ daysOff, onChanged }: Props) {
  const [open, setOpen] = useState(false);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [label, setLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (f: () => Promise<DayOff[]>, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      const days = await f();
      after?.();
      onChanged(days);
    } catch (e) {
      setError(toApiError(e).message);
    } finally {
      setBusy(false);
    }
  };
  const close = () => {
    setOpen(false);
    setFrom("");
    setTo("");
    setLabel("");
    setError(null);
  };

  return (
    <div className="plan-panel">
      <h3>
        Days off in this sprint
        {!open && (
          <button type="button" onClick={() => setOpen(true)}>
            + Add day off
          </button>
        )}
      </h3>
      {daysOff.map((d) => (
        <div className="off" key={`${d.from}/${d.to}`}>
          <span>
            {fmtRange(d.from, d.to)}
            {d.label && <span className="muted"> · {d.label}</span>}
          </span>
          <button
            type="button"
            className="x"
            title="Remove"
            disabled={busy}
            onClick={() => run(() => removeDayOff(d.from, d.to))}
          >
            ✕
          </button>
        </div>
      ))}
      <div className="foot">Saturdays and Sundays are always off.</div>
      {open && (
        <form
          className="addform"
          onSubmit={(e) => {
            e.preventDefault();
            run(() => addDayOff(from, to || from, label), close);
          }}
        >
          <label>
            From
            <input
              type="date"
              required
              value={from}
              onChange={(e) => setFrom(e.target.value)}
            />
          </label>
          <label>
            To
            <input
              type="date"
              value={to}
              min={from || undefined}
              placeholder="same day"
              onChange={(e) => setTo(e.target.value)}
            />
          </label>
          <label>
            Label
            <input
              type="text"
              placeholder="optional"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />
          </label>
          {error && <div className="err-text">{error}</div>}
          <div className="btns">
            <button type="button" onClick={close}>
              Cancel
            </button>
            <button type="submit" className="primary" disabled={busy || !from}>
              Add
            </button>
          </div>
        </form>
      )}
      {!open && error && <div className="err-text">{error}</div>}
    </div>
  );
}
