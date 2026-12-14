import { useState } from "react";
import type { WorktreePlan } from "../api";

interface Props {
  plan: WorktreePlan;
  busy: boolean;
  onConfirm: (base: string | null) => void;
  onClose: () => void;
}

export default function ConfirmWorktree({ plan, busy, onConfirm, onClose }: Props) {
  const [base, setBase] = useState("");

  if (plan.kind === "Conflict") {
    return (
      <div className="confirm">
        <p>{plan.reason}</p>
        <div className="actions">
          <button type="button" onClick={onClose}>
            Закрыть
          </button>
        </div>
      </div>
    );
  }

  const needsBase = plan.kind === "AddNewBranch" && plan.base == null;
  let text: React.ReactNode;
  if (plan.kind === "Reuse") {
    text = <>Использовать существующий worktree <code>{plan.path}</code></>;
  } else if (plan.kind === "AddExistingBranch") {
    text = (
      <>
        Создать worktree <code>{plan.path}</code> из существующей ветки{" "}
        <code>{plan.branch}</code>
      </>
    );
  } else {
    text = (
      <>
        Создать ветку <code>{plan.branch}</code> от{" "}
        <code>{plan.base ?? (base || "…")}</code> и worktree <code>{plan.path}</code>
      </>
    );
  }

  return (
    <div className="confirm">
      <p>{text}</p>
      {plan.kind === "AddNewBranch" && needsBase && (
        <select value={base} onChange={(e) => setBase(e.target.value)}>
          <option value="">Выберите базовую ветку…</option>
          {plan.local_branches.map((b) => (
            <option key={b} value={b}>
              {b}
            </option>
          ))}
        </select>
      )}
      <div className="actions">
        <button type="button" onClick={onClose} disabled={busy}>
          Отмена
        </button>
        <button
          type="button"
          className="primary"
          disabled={busy || (needsBase && !base)}
          onClick={() => onConfirm(needsBase ? base : null)}
        >
          {plan.kind === "Reuse" ? "Запустить" : "Создать и запустить"}
        </button>
      </div>
    </div>
  );
}
