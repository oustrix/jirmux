import { useRef, useState } from "react";
import { setAgentEnv } from "../../api";
import type { EnvVar } from "../../bindings/EnvVar";
import { toApiError } from "../../errors";
import { useSerialSave } from "../../useSerialSave";
import "./AgentSection.css";
import { Group, Row, SaveMark, type SectionProps } from "./ui";

const NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const RESERVED_RE = /^Reserved shell variable: (.+)$/;

type DraftRow = { key: number; name: string; value: string };
type Entry = { row: number; v: EnvVar };

function plan(
  saved: EnvVar[],
  rows: { name: string; value: string; orig: string | null }[],
): { entries: Entry[]; errors: Map<number, string> } {
  const entries: Entry[] = [];
  const errors = new Map<number, string>();
  const used = new Set<string>();
  // Names held by rows that keep their saved name: other rows cannot take them.
  const stable = new Set(
    rows
      .filter((r) => r.orig !== null && r.name.trim() === r.orig)
      .map((r) => r.orig),
  );
  rows.forEach((r, i) => {
    const name = r.name.trim();
    const prev =
      r.orig === null ? undefined : saved.find((s) => s.name === r.orig);
    const fallback = () => {
      if (prev && !used.has(prev.name)) {
        used.add(prev.name);
        entries.push({ row: i, v: prev });
      }
    };
    if (name === "") {
      if (prev) {
        errors.set(i, "Name is required");
        fallback();
      }
      return;
    }
    if (!NAME_RE.test(name)) {
      errors.set(i, `Invalid environment variable name: ${name}`);
      fallback();
      return;
    }
    if (used.has(name) || (stable.has(name) && r.orig !== name)) {
      errors.set(i, `Duplicate environment variable: ${name}`);
      fallback();
      return;
    }
    used.add(name);
    entries.push({ row: i, v: { name, value: r.value } });
  });
  return { entries, errors };
}

/**
 * Variables to send for a draft, plus per-row errors. Row i of the draft
 * corresponds to saved[i]; an invalid edit never drops the saved variable.
 */
export function envToSend(
  saved: EnvVar[],
  draft: EnvVar[],
): { send: EnvVar[]; errors: Map<number, string> } {
  const { entries, errors } = plan(
    saved,
    draft.map((d, i) => ({ ...d, orig: saved[i]?.name ?? null })),
  );
  return { send: entries.map((e) => e.v), errors };
}

/** Re-keys per-row errors from draft index to the row's stable key. */
const byKey = (errs: Map<number, string>, draft: DraftRow[]) =>
  new Map([...errs].map(([i, msg]) => [draft[i].key, msg]));

const sameEnv = (a: EnvVar[], b: EnvVar[]) =>
  a.length === b.length &&
  a.every((x, i) => x.name === b[i].name && x.value === b[i].value);

export default function AgentSection({
  settings,
  onChanged,
  highlight,
}: SectionProps) {
  const nextKey = useRef(settings.agent_env.length);
  const [rows, setRows] = useState<DraftRow[]>(() =>
    settings.agent_env.map((v, i) => ({ key: i, ...v })),
  );
  const [errors, setErrors] = useState<Map<number, string>>(new Map());
  const savedRef = useRef(settings.agent_env);
  // Saved name of each row, by key; read when a save runs, not when submitted.
  const origRef = useRef(
    new Map<number, string | null>(
      settings.agent_env.map((v, i) => [i, v.name]),
    ),
  );
  const planDraft = (ds: DraftRow[]) =>
    plan(
      savedRef.current,
      ds.map((d) => ({ ...d, orig: origRef.current.get(d.key) ?? null })),
    );

  const { submit, status, error } = useSerialSave<DraftRow[]>(async (draft) => {
    let { entries, errors: errs } = planDraft(draft);
    for (;;) {
      try {
        await setAgentEnv(entries.map((e) => e.v));
        break;
      } catch (e) {
        const m = RESERVED_RE.exec(toApiError(e).message);
        const hit = m && entries.find((x) => x.v.name === m[1]);
        if (!m || !hit) throw e;
        errs = new Map(errs).set(hit.row, m[0]);
        const prev = savedRef.current.find(
          (s) => s.name === origRef.current.get(draft[hit.row].key),
        );
        const at = entries.indexOf(hit);
        entries = entries.filter((x) => x !== hit);
        if (
          prev &&
          prev.name !== hit.v.name &&
          !entries.some((x) => x.v.name === prev.name)
        ) {
          entries.splice(at, 0, { row: hit.row, v: prev });
        }
      }
    }
    const sent = entries.map((e) => e.v);
    savedRef.current = sent;
    for (const e of entries) {
      const row = draft[e.row];
      if (row.name.trim() === e.v.name) {
        origRef.current.set(row.key, e.v.name);
      }
    }
    setErrors(byKey(errs, draft));
    onChanged({ agent_env: sent });
  });

  const commit = (next: DraftRow[]) => {
    const { entries, errors: errs } = planDraft(next);
    if (
      sameEnv(
        entries.map((e) => e.v),
        savedRef.current,
      )
    ) {
      setErrors(byKey(errs, next));
      return;
    }
    submit(next);
  };

  const edit = (key: number, field: "name" | "value", v: string) =>
    setRows((rs) => rs.map((r) => (r.key === key ? { ...r, [field]: v } : r)));

  const remove = (key: number) => {
    const next = rows.filter((r) => r.key !== key);
    setRows(next);
    commit(next);
  };

  return (
    <Group>
      <Row
        id="agent.env"
        label="Environment variables"
        hint="Applied to new and resumed agent sessions. Values are used literally ($VAR is not expanded) and stored in plain text."
        highlight={highlight}
      >
        <div className="st-env">
          {rows.map((r, i) => (
            <div key={r.key}>
              <fieldset
                className="st-env-row"
                aria-label={`Variable ${i + 1}`}
                onBlur={(e) => {
                  if (!e.currentTarget.contains(e.relatedTarget as Node | null))
                    commit(rows);
                }}
              >
                <input
                  className="st-env-name"
                  aria-label={`Variable name ${i + 1}`}
                  placeholder="NAME"
                  value={r.name}
                  onChange={(e) => edit(r.key, "name", e.target.value)}
                />
                <span className="st-env-eq">=</span>
                <input
                  className="st-env-val"
                  aria-label={`Variable value ${i + 1}`}
                  placeholder="value"
                  value={r.value}
                  onChange={(e) => edit(r.key, "value", e.target.value)}
                />
                <button
                  type="button"
                  className="st-env-del"
                  aria-label={`Remove variable ${i + 1}`}
                  onClick={() => remove(r.key)}
                >
                  ✕
                </button>
              </fieldset>
              {errors.has(r.key) && (
                <div className="err-text st-env-err">{errors.get(r.key)}</div>
              )}
            </div>
          ))}
          <button
            type="button"
            className="st-env-add"
            onClick={() =>
              setRows((rs) => [
                ...rs,
                { key: nextKey.current++, name: "", value: "" },
              ])
            }
          >
            + Add variable
          </button>
          <SaveMark status={status} message={error?.message} />
        </div>
      </Row>
    </Group>
  );
}
