import { useEffect, useRef, useState } from "react";
import { setStatusOrder } from "../../api";
import { useSerialSave } from "../../useSerialSave";
import "./BoardSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

const LONG_HINT =
  "Statuses are case-insensitive; a line also matches statuses that contain it (progress matches In Progress). Columns stay grouped as To Do, In Progress and Done in Jira; inside a group listed statuses come first, in this order.";

const KEY_DELTA: Record<string, number> = { ArrowUp: -1, ArrowDown: 1 };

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
  // Row being dragged and the row it is over, set and cleared together.
  const [drag, setDrag] = useState<{ from: number; over: number } | null>(null);
  const focusIdx = useRef<number | null>(null);
  const rows = useRef<(HTMLLIElement | null)[]>([]);

  const save = useSerialSave<string[]>(async (v) => {
    await setStatusOrder(v);
    onChanged({ status_order: v });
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

  const itemClass = (i: number) => {
    if (!drag) return "bd-item";
    if (drag.from === i) return "bd-item dragging";
    if (drag.over !== i) return "bd-item";
    return drag.from < i ? "bd-item over-below" : "bd-item over-above";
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
              className={itemClass(i)}
              draggable
              // biome-ignore lint/a11y/noNoninteractiveTabindex: focusable row for Alt+Arrow keyboard reordering
              tabIndex={0}
              onDragStart={(e) => {
                setDrag({ from: i, over: i });
                e.dataTransfer?.setData("text/plain", s);
              }}
              onDragOver={(e) => {
                e.preventDefault();
                setDrag((d) => d && { ...d, over: i });
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (drag) reorder(drag.from, i);
                setDrag(null);
              }}
              onDragEnd={() => setDrag(null)}
              onKeyDown={(e) => {
                if (!e.altKey) return;
                const delta = KEY_DELTA[e.key];
                if (delta === undefined) return;
                e.preventDefault();
                const next = move(list, i, i + delta);
                if (next === list) return;
                focusIdx.current = i + delta;
                commit(next);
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
