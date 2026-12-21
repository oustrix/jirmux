import type { Issue } from "../api";
import { kindLabel, taskKind } from "../taskKind";

export default function KindLabel({ issue }: { issue: Issue }) {
  return (
    <span className={`kind-label kind-${taskKind(issue)}`}>
      {kindLabel(issue)}
    </span>
  );
}
