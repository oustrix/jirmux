import { useEffect, useRef, useState } from "react";
import { setStatusOrder } from "../../api";
import { useSerialSave } from "../../useSerialSave";
import "./BoardSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

const LONG_HINT =
  "Statuses are case-insensitive; a line also matches statuses that contain it (progress matches In Progress). Columns stay grouped as To Do, In Progress and Done in Jira; inside a group listed statuses come first, in this order.";

export function move<T>(list: T[], from: number, to: number): T[] {
  if (
    from === to ||
    from < 0 ||
    to < 0 ||
    from >= list.length ||
    to >= list.length
  ) {
    return list;
  }
  const next = list.slice();
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item);
  return next;
}

export default function BoardSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const [list, setList] = useState(settings.status_order);
  const [draft, setDraft] = useState("");
  const [drag, setDrag] = useState<number | null>(null);
  const [over, setOver] = useState<number | null>(null);
  const focusIdx = useRef<number | null>(null);
  const rows = useRef<(HTMLLIElement | null)[]>([]);

  const save = useSerialSave<string[]>(async (v) => {
    await setStatusOrder(v);
    onChanged({ ...settings, status_order: v });
  });

  useEffect(() => {
    if (focusIdx.current !== null) {
      rows.current[focusIdx.current]?.focus();
      focusIdx.current = null;
    }
  });

  const commit = (next: string[]) => {
    setList(next);
    save.submit(next);
  };

  const add = () => {
    const name = draft.trim();
    if (!name) return;
    setDraft("");
    if (list.some((s) => s.toLowerCase() === name.toLowerCase())) return;
    commit([...list, name]);
  };

  const reorder = (from: number, to: number) => {
    const next = move(list, from, to);
    if (next !== list) commit(next);
  };

  return (
    <Group footer="Statuses stay grouped as To Do, In Progress and Done. Partial, case-insensitive match.">
      <Row id="board.order" label="Column order" highlight={highlight}>
        <span
          className="bd-info"
          title={LONG_HINT}
          role="img"
          aria-label="About column order"
        >
          ⓘ
        </span>
        <SaveMark status={save.status} message={save.error?.message} />
        <button
          type="button"
          onClick={() => commit(settings.default_status_order)}
        >
          Reset to default
        </button>
      </Row>
      {list.length === 0 ? (
        <div className="bd-empty">No statuses: columns follow Jira order.</div>
      ) : (
        <ul className="bd-list">
          {list.map((s, i) => (
            <li
              key={s}
              ref={(el) => {
                rows.current[i] = el;
              }}
              className={`bd-item${drag === i ? " dragging" : ""}${over === i && drag !== null && drag !== i ? (drag < i ? " over-below" : " over-above") : ""}`}
              draggable
              // biome-ignore lint/a11y/noNoninteractiveTabindex: focusable row for Alt+Arrow keyboard reordering
              tabIndex={0}
              onDragStart={(e) => {
                setDrag(i);
                e.dataTransfer?.setData("text/plain", s);
              }}
              onDragOver={(e) => {
                e.preventDefault();
                setOver(i);
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (drag !== null) reorder(drag, i);
                setDrag(null);
                setOver(null);
              }}
              onDragEnd={() => {
                setDrag(null);
                setOver(null);
              }}
              onKeyDown={(e) => {
                if (!e.altKey) return;
                const to =
                  e.key === "ArrowUp"
                    ? i - 1
                    : e.key === "ArrowDown"
                      ? i + 1
                      : null;
                if (to === null) return;
                e.preventDefault();
                if (to >= 0 && to < list.length) {
                  focusIdx.current = to;
                  reorder(i, to);
                }
              }}
            >
              <span className="bd-grip" aria-hidden="true">
                ⠿
              </span>
              <span className="bd-name">{s}</span>
              <button
                type="button"
                className="bd-remove"
                aria-label={`Remove ${s}`}
                onClick={() => commit(list.filter((_, j) => j !== i))}
              >
                ✕
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="st-row">
        <input
          className="bd-add"
          aria-label="Add status"
          placeholder="Add status, then press Enter"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add();
            }
          }}
        />
      </div>
    </Group>
  );
}
