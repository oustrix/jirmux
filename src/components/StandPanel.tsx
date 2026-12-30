import { useState } from "react";
import type { Fits, PipelineView, Run, StepRun } from "../api";
import { copyRich } from "../clipboard";
import { toApiError } from "../errors";
import { standCheckStep, standPlanStep } from "../pipeline";
import JiraHtml from "./JiraHtml";
import { type Settles, ToSettle } from "./ReviewPanel";

/** A text for Jira, to be pasted there by hand. */
export function Copied({
  html,
  wiki,
  where,
}: {
  html: string;
  wiki: string;
  where: string;
}) {
  // What was copied: another text is not on the clipboard yet.
  const [copied, setCopied] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const copy = () => {
    setError(null);
    copyRich(wiki, html).then(
      () => setCopied(wiki),
      (e) => setError(toApiError(e).message),
    );
  };
  return (
    <>
      <div className="pl-acts">
        <button type="button" onClick={copy}>
          {copied === wiki ? "Copied" : "Copy"}
        </button>
        <span className={error ? "pl-err" : "muted"} role="status">
          {error ? `Not copied: ${error}` : where}
        </span>
      </div>
      <JiraHtml html={html} />
    </>
  );
}

const FITS: Record<Fits, string> = {
  holds: "✓ as planned",
  changed: "~ changed",
  differs: "✕ differs from the solution",
  added: "+ added",
};

/** How the code fits the plan, by its points. */
function Verdicts({ result }: { result: StepRun["result"] }) {
  if (result?.kind !== "stand_check" || result.points.length === 0) return null;
  return (
    <section className="pl-points">
      <h4>Compared with the code</h4>
      <ol>
        {result.points.map((p) => (
          <li key={p.id} value={p.id}>
            <b className={p.verdict}>{FITS[p.verdict]}</b> {p.check}
            {p.verdict !== "holds" && p.note && (
              <span className="muted"> · {p.note}</span>
            )}
            {p.was && <p className="muted">Expected before: {p.was}</p>}
          </li>
        ))}
      </ol>
    </section>
  );
}

function PlanText({ view, step }: { view: PipelineView; step: string }) {
  const plan = view.stand[step];
  return plan && <Copied {...plan} where="Paste it into the issue" />;
}

/** The panel of a step of Manual QA. */
export function StandResult({
  run,
  view,
  step,
  ...settles
}: { run: Run; view: PipelineView; step: string } & Settles) {
  const result = run.steps[step]?.result;
  const checks = standCheckStep(run)?.id === step;
  return (
    <>
      {checks && <ToSettle run={run} of="stand" {...settles} />}
      <Verdicts result={result} />
      {result?.kind === "stand_check" && result.points.length === 0 && (
        <p className="muted">There was nothing to compare.</p>
      )}
      <PlanText view={view} step={step} />
    </>
  );
}

/** On a ready run: what is left to be tried by hand. */
export function OnStand({ run, view }: { run: Run; view: PipelineView }) {
  const [plan, check] = [standPlanStep(run)?.id, standCheckStep(run)?.id];
  if (plan === undefined) return null;
  const compared = check === undefined ? undefined : run.steps[check];
  const last = check !== undefined && view.stand[check] ? check : plan;
  return (
    <>
      <h4>To try on the stand</h4>
      {run.steps[plan]?.skipped && (
        <p className="pl-warn">No plan: you let the code go on without it.</p>
      )}
      {compared?.skipped && (
        <p className="pl-warn">
          Not compared with the code: you let it go on without that.
        </p>
      )}
      {compared?.accepted && (
        <p className="pl-warn">
          You accepted where the code differs from the solution.
        </p>
      )}
      <Verdicts result={compared?.result ?? null} />
      <PlanText view={view} step={last} />
    </>
  );
}
