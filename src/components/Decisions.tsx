import { useId, useState } from "react";
import type { Choice, Decision, Pick, Solution } from "../api";
import { isClear, pickedOption, whyYours } from "../pipeline";

/** The options of one, as radio buttons. `picked`: by number. */
function Options({
  decision: { options, recommended, why },
  picked,
  busy,
  onPick,
}: {
  decision: Decision;
  picked: number | null;
  busy: boolean;
  onPick: (option: number) => void;
}) {
  const name = useId();
  const all = options.map((option, i) => (
    // biome-ignore lint/suspicious/noArrayIndexKey: an agent may offer the same twice
    <label key={i}>
      <input
        type="radio"
        name={name}
        checked={picked === i + 1}
        disabled={busy}
        onChange={() => onPick(i + 1)}
      />
      <span>
        {option}
        {recommended === i + 1 && <span className="muted"> · recommended</span>}
      </span>
    </label>
  ));
  return (
    <>
      {why && <p className="muted">{why}</p>}
      {all}
    </>
  );
}

/** Those of a solution to approve: the user's with their options, then the clear
 * ones, which can be changed as well. */
export function ChooseDecisions({
  decisions,
  picks,
  busy,
  onPick,
}: {
  decisions: Decision[];
  picks: Pick[];
  busy: boolean;
  onPick: (pick: Pick) => void;
}) {
  const [open, setOpen] = useState<number[]>([]);
  const options = (d: Decision) => (
    <Options
      decision={d}
      picked={pickedOption(d, picks)}
      busy={busy}
      onPick={(option) => onPick({ decision: d.id, option })}
    />
  );
  const theirs = decisions.filter((d) => !isClear(d));
  const clear = decisions.filter(isClear);
  return (
    <>
      {theirs.map((d) => (
        <fieldset key={d.id} className="pl-decision">
          <legend>
            {d.question} <span className="pl-warn">{whyYours(d)}</span>
          </legend>
          {options(d)}
        </fieldset>
      ))}
      {clear.length > 0 && (
        <>
          <h4>Taken without you</h4>
          <ul className="pl-taken">
            {clear.map((d) => (
              <li key={d.id}>
                <Taken decision={d} option={pickedOption(d, picks)} />
                <button
                  type="button"
                  aria-label={`Change: ${d.question}`}
                  aria-expanded={open.includes(d.id)}
                  onClick={() =>
                    setOpen((ids) =>
                      ids.includes(d.id)
                        ? ids.filter((id) => id !== d.id)
                        : [...ids, d.id],
                    )
                  }
                >
                  Change…
                </button>
                {open.includes(d.id) && (
                  <div className="pl-decision">{options(d)}</div>
                )}
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

function Taken({
  decision: { question, options, why },
  option,
}: {
  decision: Decision;
  option: number | null;
}) {
  return (
    <span title={why || undefined}>
      {question} <b>{option !== null && options[option - 1]}</b>
    </span>
  );
}

/** Those taken with the approved solution; without `onChange` they stay. */
export function TakenDecisions({
  solution,
  choices,
  busy,
  onChange,
}: {
  solution: Solution;
  choices: Choice[];
  busy: boolean;
  onChange?: (pick: Pick) => void;
}) {
  /** The one being changed, and the option chosen for it. */
  const [change, setChange] = useState<Pick | null>(null);
  const taken = choices.flatMap((choice) => {
    const decision = solution.decisions?.find((d) => d.id === choice.decision);
    return decision ? [{ choice, decision }] : [];
  });
  if (taken.length === 0) return null;
  return (
    <>
      <h4>Decisions</h4>
      {!onChange && (
        <p className="muted">
          First approve the new solution or keep the old one: until then nothing
          can be changed here.
        </p>
      )}
      <ul className="pl-taken">
        {taken.map(({ choice, decision: d }) => (
          <li key={d.id}>
            <Taken decision={d} option={choice.option} />
            <span className="muted">
              {choice.by_user
                ? `Yours: ${whyYours(d) || "can be undone"}`
                : "Taken: recommended, can be undone"}
            </span>
            <button
              type="button"
              aria-label={`Change: ${d.question}`}
              aria-expanded={change?.decision === d.id}
              disabled={busy || !onChange}
              onClick={() =>
                setChange(
                  change?.decision === d.id
                    ? null
                    : { decision: d.id, option: choice.option },
                )
              }
            >
              Change…
            </button>
            {onChange && change?.decision === d.id && (
              <div className="pl-decision">
                <Options
                  decision={d}
                  picked={change.option}
                  busy={busy}
                  onPick={(option) => setChange({ decision: d.id, option })}
                />
                <div className="pl-acts">
                  <button
                    type="button"
                    disabled={busy || change.option === choice.option}
                    onClick={() => onChange(change)}
                  >
                    Take this one
                  </button>
                  <span className="muted">
                    The agents are told, and what was done is done anew where it
                    has to be.
                  </span>
                </div>
              </div>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}
