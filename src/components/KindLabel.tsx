import type { Issue } from "../api";
import { kindLabel } from "../taskKind";

export default function KindLabel({ issue }: { issue: Issue }) {
  return (
    <span className={`kind-label kind-${issue.kind}`}>{kindLabel(issue)}</span>
  );
}
