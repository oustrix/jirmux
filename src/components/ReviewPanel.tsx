import { type ReactNode, useState } from "react";
import type { Finding, LoopHold, Run, Severity, StepNow } from "../api";
import { reviewStep } from "../pipeline";
import { plural } from "../plural";

/** Why the loop has called the user, in words. */
export function loopLine(hold: LoopHold, maxRounds: number): string {
  switch (hold) {
    case "rounds":
      return `The Implementer has had ${maxRounds} rounds of fixes, and this is still left.`;
    case "no_commit":
      return "This was to be fixed, and the Implementer has committed nothing new.";
    case "no_progress":
      return "The last round has not helped: as much is found as before, some of it in the same place.";
    case "task_changed":
      return "The task has changed or was analysed again after the approval, so nothing goes back by itself.";
  }
}

/** What the review does; `stage` as revmux names it. */
export function stageLine(stage: StepNow["stage"]): string {
  if (!stage) return "Prepares the review.";
  const [repo, name] = stage;
  return name === "find"
    ? `Looks at ${repo}.`
    : `Verifies what it has found in ${repo}.`;
}

/** "Round 2 of 3" */
export const roundLine = (
  { factory, fixing: { rounds } }: Run,
  maxRounds: number,
) => (factory?.fixes && rounds > 0 ? `Round ${rounds} of ${maxRounds}` : "");

const GRAVITY: Severity[] = ["critical", "major", "minor"];

/** By repository, the gravest first. `box`: what is asked about one. */
export function Findings({
  all,
  title,
  box,
}: {
  all: Finding[];
  title: string;
  box?: (finding: Finding) => ReactNode;
}) {
  const repos = [...new Set(all.map((f) => f.repo))];
  return repos.map((repo) => (
    <section key={repo} className="pl-found">
      <h4>
        {title} {repo}
      </h4>
      <ul>
        {all
          .filter((f) => f.repo === repo)
          .sort(
            (a, b) =>
              GRAVITY.indexOf(a.severity) - GRAVITY.indexOf(b.severity) ||
              a.id - b.id,
          )
          .map((f) => (
            // Notes have no number.
            <li key={`${f.id} ${f.file} ${f.line} ${f.title}`}>
              <div className="pl-top">
                <b className={f.severity}>{f.severity}</b>
                <b>
                  {f.id > 0 && `R${f.id} · `}
                  {f.title}
                </b>
                {f.file && <code>{placeOf(f)}</code>}
                {!f.checked && <span className="muted">not confirmed</span>}
              </div>
              {f.body && <p>{f.body}</p>}
              {f.fix && (
                <p>
                  <span className="muted">Suggested:</span> {f.fix}
                </p>
              )}
              <Answer finding={f} />
              {box?.(f)}
            </li>
          ))}
      </ul>
    </section>
  ));
}

function placeOf({ file, line, end_line }: Finding): string {
  if (line === 0) return file;
  return end_line > line ? `${file}:${line}–${end_line}` : `${file}:${line}`;
}

function Answer({ finding: { stand, point } }: { finding: Finding }) {
  switch (stand.kind) {
    case "open":
      return null;
    case "sent":
      return <p className="muted">Sent to the Implementer</p>;
    case "fixed":
      return <p className="pl-answer">Implementer: fixed</p>;
    case "disputed":
      return (
        <p className="pl-answer">
          <b>The Implementer disputes it:</b> {stand.why}
          {stand.insists && (
            <span className="pl-warn">
              {point == null ? " The reviewer insists." : " Manual QA insists."}
            </span>
          )}
        </p>
      );
    case "agreed":
      return (
        <p className="pl-answer">
          <b>You agreed with the Implementer:</b> {stand.why}
        </p>
      );
  }
}

export interface Settles {
  busy: boolean;
  /** Without it the disputes are not the user's yet. */
  onSettle?: (fix: number[]) => void;
}

/** Whose findings: a point of the plan for the stand tells. */
type Finder = "review" | "stand";
const foundBy = (run: Run, of: Finder) =>
  run.book.findings.filter((f) => (f.point != null) === (of === "stand"));

/** What a check has found, and what becomes of the disputed ones. */
export function ToSettle({
  run,
  of,
  busy,
  onSettle,
}: { run: Run; of: Finder } & Settles) {
  const [chosen, setChosen] = useState<number[]>([]);
  // All are settled at once, so none of the other check may go unseen.
  const own = foundBy(run, of);
  const others = run.book.findings.filter(
    (f) => onSettle && f.stand.kind === "disputed" && !own.includes(f),
  );
  const all = [...own, ...others];
  // One that is not disputed any more has no box.
  const fix = all
    .filter((f) => f.stand.kind === "disputed" && chosen.includes(f.id))
    .map((f) => f.id);
  return (
    <>
      <Findings
        all={all}
        title="Found in"
        box={(f) =>
          onSettle &&
          f.stand.kind === "disputed" && (
            <label>
              <input
                type="checkbox"
                checked={chosen.includes(f.id)}
                onChange={({ target }) =>
                  setChosen((all) =>
                    target.checked
                      ? [...all, f.id]
                      : all.filter((id) => id !== f.id),
                  )
                }
              />
              Have it fixed
            </label>
          )
        }
      />
      {onSettle && (
        <div className="pl-acts">
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => onSettle(fix)}
          >
            {fix.length > 0
              ? `Have ${fix.length} fixed`
              : "Agree with the Implementer"}
          </button>
        </div>
      )}
    </>
  );
}

export function ReviewResult({ run, ...settles }: { run: Run } & Settles) {
  const findings = foundBy(run, "review");
  const step = reviewStep(run);
  const result = step && run.steps[step.id]?.result;
  const reports = result?.kind === "review" ? result.reports : [];
  const notes = reports.flatMap((r) => r.notes);
  const questions = reports.flatMap((r) => r.questions);
  return (
    <>
      {result && findings.length === 0 && (
        <p className="muted">
          {reports.every((r) => r.from === r.to)
            ? "There were no commits to review."
            : run.book.last_id === 0
              ? "Nothing was found."
              : "Nothing is left of what was found."}
        </p>
      )}
      <ToSettle run={run} of="review" {...settles} />
      {notes.length + questions.length > 0 && (
        <details>
          <summary>Seen beside it, not sent to anyone</summary>
          <Findings all={notes} title="Notes on" />
          {questions.length > 0 && (
            <ul>
              {questions.map((q, i) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: a reviewer may ask the same twice
                <li key={i}>{q}</li>
              ))}
            </ul>
          )}
        </details>
      )}
    </>
  );
}

/** On a ready run: what the review says about its commits. */
export function Reviewed({ run }: { run: Run }) {
  const step = reviewStep(run);
  const s = step && run.steps[step.id];
  const not = (why: string) => <p className="pl-warn">Not reviewed: {why}.</p>;
  if (!s) return not("the factory had no review");
  if (s.skipped)
    return (
      <>
        {not("you let the code go on without it")}
        <Findings all={foundBy(run, "review")} title="Found before in" />
      </>
    );
  if (s.result?.kind !== "review") return null;
  const commits = s.result.reports.map(
    ({ repo, to }) => `${repo} at ${to.slice(0, 7)}`,
  );
  const { rounds } = run.fixing;
  return (
    <>
      <h4>Review</h4>
      <p>
        Reviewed: {commits.join(", ")}
        {rounds > 0 && ` · ${plural(rounds, "round")} of fixes`}
      </p>
      {s.accepted && (
        <p className="pl-warn">You accepted what the review found as it is.</p>
      )}
      <Findings all={foundBy(run, "review")} title="Left in" />
    </>
  );
}
