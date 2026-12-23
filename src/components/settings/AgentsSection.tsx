import {
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import {
  type Access,
  type Agent,
  type AgentEntry,
  agentFixedText,
  type ClaudeInfo,
  createAgent,
  deleteAgent,
  listAgents,
  listSkills,
  type McpServer,
  resetAgent,
  saveAgent,
} from "../../api";
import { confirmDeleteAgent, confirmResetAgent } from "../../dialog";
import { toApiError } from "../../errors";
import { useClaudeInfo } from "../../useClaudeInfo";
import { usePoll } from "../../usePoll";
import { useSerialSave } from "../../useSerialSave";
import { findModel } from "../ModelMenu";
import { afterAgentWrites, agentWrite } from "./agentWrites";
import "./AgentsSection.css";
import { type PaneProps, SaveMark } from "./ui";

/** Files may be changed by hand meanwhile. */
const FILES_MS = 5_000;
const SKILLS_MS = 60_000;

const ACCESS: [Access, string][] = [
  ["read", "Read"],
  ["edit", "Edit code"],
];
const SERVERS: [McpServer, string][] = [
  ["codebase_memory", "codebase-memory"],
  ["jira", "Jira and Confluence, reading"],
];
/** What the backend takes for an id; a file may be called anything. */
const ID = /^[a-z0-9-]+$/;

const FIELDS = ["name", "prompt", "model", "access", "skills", "mcp"] as const;
const equal = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);
const same = (a: Agent, b: Agent) => FIELDS.every((f) => equal(a[f], b[f]));

/** `now` with the fields where `typed` differs from what it began with. */
function merge(typed: Agent, was: Agent, now: Agent): Agent {
  const next = { ...now };
  for (const f of FIELDS) {
    if (!equal(typed[f], was[f])) Object.assign(next, { [f]: typed[f] });
  }
  return same(next, typed) ? typed : next;
}

const nameError = (a: Agent) => (a.name.trim() ? null : "The name is empty");
const promptError = (a: Agent) =>
  a.prompt.trim() ? null : "The prompt is empty";

/** A name is one line, also when pasted. */
const oneLine = (text: string) => text.replace(/\p{Cc}/gu, " ");

type Claude = { info: ClaudeInfo | null; error: string | null };
type Skills = { list: string; names: string[] | null };
type Op = { save: Agent } | "reset" | "delete";

export default function AgentsSection({ highlight, active }: PaneProps) {
  const { data, error, refresh } = usePoll(
    () => afterAgentWrites(listAgents),
    FILES_MS,
    { active },
  );
  const { data: found } = usePoll(listSkills, SKILLS_MS, { active });
  const claude = useClaudeInfo(active);
  const names = found?.map((s) => s.name) ?? null;
  const list = useId();
  // The last one first: one just created is not in the list yet.
  const [picked, setPicked] = useState<string[]>([]);
  const has = (id: string) => data?.some((e) => e.agent.id === id);
  const current = picked.find(has) ?? data?.[0]?.agent.id;
  const pick = (id: string) => setPicked(current ? [id, current] : [id]);

  return (
    <>
      {error && <p className="err-text">{error.message}</p>}
      {!data && !error && <p className="st-desc">Loading…</p>}
      {data && (
        <div
          className={`st-group ag-box${highlight.has("agents.list") ? " st-hit" : ""}`}
          data-row="agents.list"
        >
          <nav className="ag-list" aria-label="Agents">
            {data.map(({ agent, error }) => (
              <button
                key={agent.id}
                type="button"
                aria-current={agent.id === current}
                onClick={() => pick(agent.id)}
              >
                {agent.name}
                {error ? (
                  <small className="err-text">cannot be read</small>
                ) : (
                  <small>
                    {ACCESS.find(
                      ([a]) => a === agent.access,
                    )?.[1].toLowerCase()}
                  </small>
                )}
              </button>
            ))}
            <NewAgent
              onCreated={(id) => {
                pick(id);
                refresh();
              }}
            />
          </nav>
          <div className="ag-forms">
            {/* All stay mounted: each keeps what is typed and its saves. */}
            {data.map((entry) => (
              <AgentForm
                key={entry.agent.id}
                entry={entry}
                shown={active && entry.agent.id === current}
                claude={claude}
                skills={{ list, names }}
                onWritten={refresh}
              />
            ))}
          </div>
          <datalist id={list}>
            {names?.map((name) => (
              <option key={name} value={name} />
            ))}
          </datalist>
        </div>
      )}
    </>
  );
}

function NewAgent({ onCreated }: { onCreated: (id: string) => void }) {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const close = () => {
    setOpen(false);
    setName("");
    setError(null);
  };
  const create = async (e: FormEvent) => {
    e.preventDefault();
    if (busy || !name.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const { id } = await agentWrite(createAgent(name.trim()));
      close();
      onCreated(id);
    } catch (e) {
      setError(toApiError(e).message);
    } finally {
      setBusy(false);
    }
  };

  if (!open) {
    return (
      <button type="button" className="ag-new" onClick={() => setOpen(true)}>
        + New agent
      </button>
    );
  }
  return (
    <form className="ag-create" onSubmit={(e) => void create(e)}>
      <input
        autoFocus
        className="ag-in"
        aria-label="Name of the new agent"
        placeholder="Name"
        value={name}
        onChange={(e) => setName(oneLine(e.target.value))}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          e.preventDefault();
          close();
        }}
      />
      {error && <div className="err-text">{error}</div>}
      <div className="ag-acts">
        <button type="submit" disabled={busy || !name.trim()}>
          Create
        </button>
        <button type="button" onClick={close}>
          Cancel
        </button>
      </div>
    </form>
  );
}

function AgentForm({
  entry,
  shown,
  claude,
  skills,
  onWritten,
}: {
  entry: AgentEntry;
  shown: boolean;
  claude: Claude;
  skills: Skills;
  onWritten: () => void;
}) {
  const { id } = entry.agent;
  const [draft, setDraft] = useState(entry.agent);
  // As `draft`, also between two renders.
  const typed = useRef(entry.agent);
  // What the file holds, and what it will hold after the saves on their way.
  const saved = useRef(entry.agent);
  const target = useRef(entry.agent);
  const deleted = useRef(false);
  const [skill, setSkill] = useState("");

  const show = (next: Agent) => {
    typed.current = next;
    setDraft(next);
  };

  const { submit, status, error } = useSerialSave<Op>(
    async (op, { isLatest }) => {
      try {
        if (op === "reset") await agentWrite(resetAgent(id));
        else if (op === "delete") await agentWrite(deleteAgent(id));
        else await agentWrite(saveAgent(op.save));
      } catch (e) {
        // The next blur sends it again.
        if (isLatest()) target.current = saved.current;
        throw e;
      }
      if (op === "delete") deleted.current = true;
      // What was typed goes too; the list brings the original.
      else if (op === "reset") show(target.current);
      else saved.current = op.save;
      onWritten();
    },
  );

  useEffect(() => {
    // One with an error only stands in for the file.
    if (entry.error) return;
    const next = merge(typed.current, target.current, entry.agent);
    saved.current = entry.agent;
    target.current = entry.agent;
    typed.current = next;
    setDraft(next);
  }, [entry]);

  const commit = () => {
    const next = typed.current;
    if (deleted.current || entry.error) return;
    if (nameError(next) || promptError(next)) return;
    if (same(next, target.current)) return;
    target.current = next;
    submit({ save: next });
  };
  const edit = (patch: Partial<Agent>) => show({ ...typed.current, ...patch });
  const choose = (patch: Partial<Agent>) => {
    edit(patch);
    commit();
  };
  const addSkill = () => {
    const name = skill.trim();
    setSkill("");
    if (name && !typed.current.skills.includes(name))
      choose({ skills: [...typed.current.skills, name] });
  };

  // Leaving takes the field away without a blur.
  const leave = useRef(() => {});
  leave.current = () => {
    addSkill();
    commit();
  };
  useEffect(() => {
    if (shown) return () => leave.current();
  }, [shown]);

  const ask = async (op: "reset" | "delete") => {
    const { name } = entry.agent;
    const sure = op === "reset" ? confirmResetAgent : confirmDeleteAgent;
    if (await sure(name)) submit(op);
  };

  const onSkillKey = (e: KeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      addSkill();
    } else if (e.key === "Escape" && skill) {
      e.preventDefault();
      setSkill("");
    }
  };

  const acts = (
    <div className="ag-acts">
      {entry.builtin && (entry.changed || entry.error) && (
        <button type="button" onClick={() => void ask("reset")}>
          Reset to default
        </button>
      )}
      {!entry.builtin && ID.test(id) && (
        <button type="button" onClick={() => void ask("delete")}>
          Delete
        </button>
      )}
      <SaveMark status={status} message={error?.message} />
    </div>
  );

  if (entry.error) {
    return (
      <div className="ag-form" hidden={!shown}>
        <p className="ag-broken err-text">{entry.error}</p>
        {acts}
      </div>
    );
  }
  const badName = nameError(draft);
  const badPrompt = promptError(draft);
  return (
    <div className="ag-form" hidden={!shown}>
      <Field label="Name" error={badName}>
        <input
          className="ag-in"
          aria-invalid={badName !== null}
          value={draft.name}
          onChange={(e) => edit({ name: oneLine(e.target.value) })}
          onBlur={commit}
        />
      </Field>
      <Field label="Prompt" error={badPrompt}>
        <textarea
          className="ag-in"
          rows={5}
          aria-invalid={badPrompt !== null}
          value={draft.prompt}
          onChange={(e) => edit({ prompt: e.target.value })}
          onBlur={commit}
        />
      </Field>
      <Added agent={draft} shown={shown} />
      <ModelFields
        model={draft.model}
        claude={claude}
        onChoose={(model) => choose({ model })}
      />
      <fieldset className="ag-f">
        <legend>Access</legend>
        <div className="seg">
          {ACCESS.map(([access, label]) => (
            <button
              key={access}
              type="button"
              className={draft.access === access ? "on" : ""}
              aria-pressed={draft.access === access}
              onClick={() => choose({ access })}
            >
              {label}
            </button>
          ))}
        </div>
      </fieldset>
      <fieldset className="ag-f">
        <legend>Skills it must use</legend>
        <div className="ag-chips">
          {draft.skills.map((name) => (
            <Chip
              key={name}
              name={name}
              missing={skills.names?.includes(name) === false}
              onRemove={() =>
                choose({ skills: draft.skills.filter((s) => s !== name) })
              }
            />
          ))}
          <input
            className="ag-in ag-skill"
            aria-label="Add a skill"
            placeholder="Add a skill"
            list={skills.list}
            value={skill}
            onChange={(e) => setSkill(oneLine(e.target.value))}
            onKeyDown={onSkillKey}
            onBlur={addSkill}
          />
        </div>
      </fieldset>
      <fieldset className="ag-f">
        <legend>MCP servers</legend>
        {draft.access === "edit" ? (
          "All of yours, as in any chat"
        ) : (
          <Servers chosen={draft.mcp} onChoose={(mcp) => choose({ mcp })} />
        )}
      </fieldset>
      {acts}
    </div>
  );
}

function Field({
  label,
  error,
  children,
}: {
  label: string;
  error?: string | null;
  children: ReactNode;
}) {
  return (
    <div className="ag-f">
      {/* biome-ignore lint/a11y/noLabelWithoutControl: the control is `children` */}
      <label>
        <span>{label}</span>
        {children}
      </label>
      {error && <div className="err-text">{error}</div>}
    </div>
  );
}

function Chip({
  name,
  missing,
  onRemove,
}: {
  name: string;
  missing?: boolean;
  onRemove: () => void;
}) {
  return (
    <span className="ag-chip">
      {name}
      {missing && <small>not on this machine</small>}
      <button type="button" aria-label={`Remove ${name}`} onClick={onRemove}>
        ×
      </button>
    </span>
  );
}

function Servers({
  chosen,
  onChoose,
}: {
  chosen: McpServer[];
  onChoose: (mcp: McpServer[]) => void;
}) {
  /** Always in one order: another one would count as a change. */
  const set = (server: McpServer, on: boolean) =>
    onChoose(
      SERVERS.map(([s]) => s).filter((s) =>
        s === server ? on : chosen.includes(s),
      ),
    );
  return (
    <div className="ag-chips">
      {SERVERS.filter(([s]) => chosen.includes(s)).map(([s, name]) => (
        <Chip key={s} name={name} onRemove={() => set(s, false)} />
      ))}
      {SERVERS.filter(([s]) => !chosen.includes(s)).map(([s, name]) => (
        <button
          key={s}
          type="button"
          aria-label={`Add ${name}`}
          onClick={() => set(s, true)}
        >
          + {name}
        </button>
      ))}
    </div>
  );
}

/** What jirmux adds to the prompt, for the access and the skills chosen now. */
function Added({ agent, shown }: { agent: Agent; shown: boolean }) {
  const [added, setAdded] = useState<{ text?: string; error?: string }>({});
  const latest = useRef(agent);
  latest.current = agent;
  const { access, skills } = agent;
  useEffect(() => {
    if (!shown) return;
    let alive = true;
    agentFixedText({ ...latest.current, access, skills }).then(
      (text) => alive && setAdded({ text }),
      (e) => alive && setAdded({ error: toApiError(e).message }),
    );
    return () => {
      alive = false;
    };
  }, [shown, access, skills]);
  return (
    <div className="ag-added">
      <b>Added by jirmux</b>
      {added.error ? (
        <div className="err-text">{added.error}</div>
      ) : (
        <div>{added.text}</div>
      )}
    </div>
  );
}

function ModelFields({
  model: { model, effort },
  claude: { info, error },
  onChoose,
}: {
  model: Agent["model"];
  claude: Claude;
  onChoose: (model: Agent["model"]) => void;
}) {
  const models = info?.models ?? [];
  const known = findModel(models, model);
  // Of the default model, when none is chosen.
  const efforts =
    findModel(models, model ?? info?.model ?? null)?.efforts ?? [];
  return (
    <>
      <div className="ag-two">
        <Field label="Model">
          <select
            className="ag-in"
            value={known?.value ?? model ?? ""}
            onChange={(e) =>
              onChoose({ model: e.target.value || null, effort })
            }
          >
            <option value="">Default</option>
            {models.map((m) => (
              <option key={m.value} value={m.value}>
                {m.name}
              </option>
            ))}
            {model && !known && <option value={model}>{model}</option>}
          </select>
        </Field>
        <Field label="Effort">
          <select
            className="ag-in"
            value={effort ?? ""}
            onChange={(e) =>
              onChoose({ model, effort: e.target.value || null })
            }
          >
            <option value="">Default</option>
            {efforts.map((e) => (
              <option key={e} value={e}>
                {e}
              </option>
            ))}
            {effort && !efforts.includes(effort) && (
              <option value={effort}>{effort}</option>
            )}
          </select>
        </Field>
      </div>
      {!info && error && (
        <p className="ag-note">The models are not known: {error}</p>
      )}
    </>
  );
}
