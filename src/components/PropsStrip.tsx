import type { ReactNode } from "react";
import type { Issue, IssueDetails } from "../api";
import { shortDate } from "../time";

interface Props {
  issue: Issue;
  details: IssueDetails | null;
}

/** Issue properties in one wrapping row; empty ones are left out. */
export default function PropsStrip({ issue, details: d }: Props) {
  const status = d?.status ?? issue.status;
  const epic = d?.epic
    ? [d.epic.key, d.epic.summary].filter(Boolean).join(" ")
    : null;
  const date = (label: string, v: string | null | undefined) =>
    v && shortDate(v) ? (
      <Prop label={label} title={v}>
        {shortDate(v)}
      </Prop>
    ) : null;
  return (
    <div className="props-strip">
      {status && <span className="status-pill">{status}</span>}
      <Prop label="Type">{d?.issue_type ?? issue.issue_type}</Prop>
      <Prop label="Priority">{d?.priority ?? issue.priority}</Prop>
      <Prop label="Assignee">{d?.assignee}</Prop>
      <Prop label="Reporter">{d?.reporter}</Prop>
      <Prop label="Points">{d?.story_points?.toString()}</Prop>
      <Prop label="Epic">{epic}</Prop>
      <Tags label="Labels" items={d?.labels} />
      <Tags label="Components" items={d?.components} />
      {date("Created", d?.created)}
      {date("Updated", d?.updated)}
      {date("Due", d?.due_date)}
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
