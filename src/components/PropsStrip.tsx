import type { ReactNode } from "react";
import type { Issue, IssueDetails } from "../api";
import { shortDate } from "../time";

interface Props {
  issue: Issue;
  details: IssueDetails | null;
}

/** Issue properties in one wrapping row; empty ones are left out. Fields
 * the board also has come from the board, which is polled more often. */
export default function PropsStrip({ issue, details: d }: Props) {
  const epic = d?.epic
    ? [d.epic.key, d.epic.summary].filter(Boolean).join(" ")
    : null;
  return (
    <div className="props-strip">
      {issue.status && <span className="status-pill">{issue.status}</span>}
      <Prop label="Type">{issue.issue_type}</Prop>
      <Prop label="Priority">{issue.priority}</Prop>
      <Prop label="Assignee">{d?.assignee}</Prop>
      <Prop label="Reporter">{d?.reporter}</Prop>
      <Prop label="Points">{d?.story_points?.toString()}</Prop>
      <Prop label="Epic">{epic}</Prop>
      <Tags label="Labels" items={d?.labels} />
      <Tags label="Components" items={d?.components} />
      <Prop label="Due" title={d?.due_date ?? undefined}>
        {shortDate(d?.due_date ?? null)}
      </Prop>
    </div>
  );
}

function Prop(p: { label: string; title?: string; children: ReactNode }) {
  if (p.children === null || p.children === undefined || p.children === "")
    return null;
  return (
    <span className="prop" title={p.title}>
      <span className="prop-label">{p.label}</span>
      <span>{p.children}</span>
    </span>
  );
}

function Tags({ label, items }: { label: string; items?: string[] }) {
  if (!items?.length) return null;
  return (
    <span className="prop">
      <span className="prop-label">{label}</span>
      {items.map((t) => (
        <span className="tag" key={t}>
          {t}
        </span>
      ))}
    </span>
  );
}
