import type { CommandRun, PipeStep, Run } from "../api";

type CommandStep = Extract<PipeStep, { kind: "command" }>;

/** What the command did in a repository. */
function outcomeLine({ outcome }: CommandRun, file?: string | null): string {
  switch (outcome.kind) {
    case "passed":
      return "✓ passed";
    case "failed":
      return `✕ failed with exit code ${outcome.code}`;
    case "unchanged":
      return "not run: no new commits";
    case "no_file":
      return `not run: it has no ${file ?? "such file"}`;
  }
}

function Runs({ step, run }: { step: CommandStep; run: Run }) {
  const result = run.steps[step.id]?.result;
  if (result?.kind !== "command") return null;
  return (
    <ul className="pl-points">
      {result.runs.map((r) => (
        <li key={r.repo}>
          <b>{r.repo}</b>:{" "}
          <span className={r.outcome.kind}>
            {outcomeLine(r, step.when_file)}
          </span>
          {r.outcome.kind === "failed" && (
            <pre className="pl-output">{r.output || "It printed nothing."}</pre>
          )}
        </li>
      ))}
    </ul>
  );
}

export const CommandResult = (p: { step: CommandStep; run: Run }) => (
  <>
    <p>
      <code>{p.step.command}</code>
    </p>
    <Runs {...p} />
  </>
);

/** On a ready run: what the commands say about its commits. */
export const Commanded = ({ run }: { run: Run }) =>
  run.scheme.steps.map((step) => {
    const s = run.steps[step.id];
    if (step.kind !== "command" || !s) return null;
    return (
      <section key={step.id}>
        <h4>{step.name}</h4>
        {s.skipped && (
          <p className="pl-warn">
            No verdict: you let the code go on without it.
          </p>
        )}
        {s.accepted && (
          <p className="pl-warn">You accepted its failure as it is.</p>
        )}
        <Runs step={step} run={run} />
      </section>
    );
  });
