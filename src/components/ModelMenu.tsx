import { useEffect, useRef, useState } from "react";
import type { ClaudeInfo, ModelChoice, ModelInfo } from "../api";

interface Props {
  /** What answers now or after this turn; null where not chosen or known. */
  current: ModelChoice;
  /** Null until Claude Code answers. */
  info: ClaudeInfo | null;
  error: string | null;
  onPick: (choice: Partial<ModelChoice>) => void;
}

/** An alias, or the full id it stands for. */
const find = (models: ModelInfo[], model: string | null) =>
  models.find((m) => m.value === model) ?? models.find((m) => m.id === model);

/** The model and the effort of a chat, and the menu that changes them. */
export default function ModelMenu({ current, info, error, onPick }: Props) {
  const [open, setOpen] = useState(false);
  const [more, setMore] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      setOpen(false);
      button.current?.focus();
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    // Capture phase: before `ChatsTab`, which would move the focus away.
    document.addEventListener("keydown", esc, true);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
      document.removeEventListener("keydown", esc, true);
    };
  }, [open]);

  const models = info?.models ?? [];
  const id = current.model ?? info?.model ?? null;
  const model = find(models, id);
  const efforts = model?.efforts ?? [];
  const effort = current.effort ?? info?.effort ?? null;
  const shownEffort = !model || efforts.length > 0 ? effort : null;
  const name = model?.name ?? id?.replace(/^claude-/, "") ?? "Model";
  // An older model in use is never hidden.
  const shown = models.filter((m) => more || !m.more || m === model);

  return (
    <div className="model-menu" ref={root}>
      <button
        type="button"
        className="model-button"
        aria-label="Model and effort"
        aria-expanded={open}
        ref={button}
        onClick={() => setOpen(!open)}
      >
        {shownEffort ? `${name} · ${shownEffort}` : name} ▾
      </button>
      {open && (
        <div className="model-pop">
          {models.length === 0 && (
            <p className={error ? "err-text" : "muted"}>
              {error ?? "Asking Claude Code…"}
            </p>
          )}
          <div className="model-list">
            {shown.map((m) => (
              <button
                key={m.value}
                type="button"
                aria-pressed={m === model}
                onClick={() => m !== model && onPick({ model: m.value })}
              >
                <span>{m.name}</span>
                <small>{m.description}</small>
              </button>
            ))}
            {shown.length < models.length && (
              <button type="button" onClick={() => setMore(true)}>
                <span className="muted">More models</span>
              </button>
            )}
          </div>
          {efforts.length > 0 && (
            <fieldset>
              <legend>Effort</legend>
              {efforts.map((e) => (
                <button
                  key={e}
                  type="button"
                  aria-pressed={e === effort}
                  onClick={() => e !== effort && onPick({ effort: e })}
                >
                  {e}
                </button>
              ))}
            </fieldset>
          )}
        </div>
      )}
    </div>
  );
}
