import { useState } from "react";
import type { WorktreePlan } from "../api";

interface Props {
  plan: WorktreePlan;
  busy: boolean;
  onConfirm: (base: string | null) => void;
  onClose: () => void;
}

export default function ConfirmWorktree({
  plan,
  busy,
  onConfirm,
  onClose,
}: Props) {
  const [base, setBase] = useState("");

  if (plan.kind === "Conflict") {
    return (
      <div className="confirm">
        <p>{plan.reason}</p>
        <div className="actions">
          <button type="button" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    );
  }

  const needsBase = plan.kind === "AddNewBranch" && plan.base == null;
  let text: React.ReactNode;
  if (plan.kind === "Reuse") {
    text = (
      <>
        Use the existing worktree <code>{plan.path}</code>
      </>
    );
  } else if (plan.kind === "AddExistingBranch") {
    text = (
      <>
        Create worktree <code>{plan.path}</code> from the existing branch{" "}
        <code>{plan.branch}</code>
      </>
    );
  } else {
    text = (
      <>
        Create branch <code>{plan.branch}</code> from{" "}
        <code>{plan.base ?? (base || "…")}</code> and worktree{" "}
        <code>{plan.path}</code>
      </>
    );
  }

  return (
    <div className="confirm">
      <p>{text}</p>
      {needsBase && (
        <select value={base} onChange={(e) => setBase(e.target.value)}>
          <option value="">Choose a base branch…</option>
          {plan.local_branches.map((b) => (
            <option key={b} value={b}>
              {b}
            </option>
          ))}
        </select>
      )}
      <div className="actions">
        <button type="button" onClick={onClose} disabled={busy}>
          Cancel
        </button>
        <button
          type="button"
          className="primary"
          disabled={busy || (needsBase && !base)}
          onClick={() => onConfirm(needsBase ? base : null)}
        >
          {plan.kind === "Reuse" ? "Start" : "Create and start"}
        </button>
      </div>
    </div>
  );
}
