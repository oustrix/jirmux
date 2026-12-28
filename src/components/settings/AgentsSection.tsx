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
import { keep, useKept } from "../../useKept";
import { usePoll } from "../../usePoll";
import { useSerialSave } from "../../useSerialSave";
import { findModel } from "../ModelMenu";
import { agentWrite, useAgentFiles } from "./agentWrites";
import "./AgentsSection.css";
import { type PaneProps, SaveMark } from "./ui";

const SKILLS_MS = 60_000;

const ACCESS: [Access, string][] = [
  ["read", "Read"],
  ["commands", "Run tests"],
  ["edit", "Edit code"],
];
const SERVERS: [McpServer, string][] = [
  ["codebase_memory", "codebase-memory"],
  ["jira", "Jira and Confluence, reading"],
];
/** What the backend takes for a command. */
const COMMAND = /^(?!-)[\w./:@=+-]+( [\w./:@=+-]+)*$/;
/** What the backend takes for an id; a file may be called anything. */
const ID = /^[a-z0-9-]+$/;

const FIELDS = [
  "name",
  "prompt",
  "model",
  "access",
  "commands",
  "skills",
  "mcp",
] as const;
/** Then the user is told, instead of trying on and on. */
const MOST_REFUSALS = 3;

type AgentField = (typeof FIELDS)[number];
const FIELD_NAMES: Record<AgentField, string> = {
  name: "Name",
  prompt: "Prompt",
  model: "Model and effort",
  access: "Access",
  commands: "Commands",
  skills: "Skills",
  mcp: "MCP servers",
};
const equal = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);
const same = (a: Agent, b: Agent) => FIELDS.every((f) => equal(a[f], b[f]));

/** `to` with these fields of `from`. */
const withFields = (to: Agent, from: Agent, fields: AgentField[]): Agent => ({
  ...to,
  ...Object.fromEntries(fields.map((f) => [f, from[f]])),
});

const nameError = (a: Agent) => (a.name.trim() ? null : "The name is empty");
const promptError = (a: Agent) =>
  a.prompt.trim() ? null : "The prompt is empty";

/** A name is one line, also when pasted. */
const oneLine = (text: string) => text.replace(/\p{Cc}/gu, " ");

type Claude = { info: ClaudeInfo | null; error: string | null };
type Skills = { list: string; names: string[] | null };
type Op = { save: Agent } | "reset" | "delete";
type Failure = { message: string; saving: boolean };

const leftKey = (id: string) => `agent:${id}`;
/** What a form that is closed leaves to the next one of its agent: text that is
 * not in the file. */
type Left = {
  typed: Agent;
  saved: Agent;
  clash: AgentField[];
  wanted: boolean;
  failure: Failure | null;
};

export default function AgentsSection({ highlight, active }: PaneProps) {
  const { data, error, refresh } = useAgentFiles(listAgents, active);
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
      // Left by one of this id whose file is gone.
      keep(leftKey(id), null);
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
  const [left, setLeft] = useKept<Left | null>(leftKey(id), null);
  const [draft, setDraft] = useState(left?.typed ?? entry.agent);
  // As `draft`, also between two renders.
  const typed = useRef(draft);
  // What the file held when last read or written, and what it will hold after
  // the saves on their way.
  const saved = useRef(left?.saved ?? entry.agent);
  const target = useRef(saved.current);
  // Something was to be saved and is not yet.
  const wanted = useRef(left?.wanted ?? false);
  // In a row, with nothing done by the user in between.
  const refusals = useRef(0);
  // An access was chosen since the file was read, maybe the one it had then.
  const choseAccess = useRef(false);
  // The fields changed both here and in the file. Nothing is saved meanwhile.
  const [clash, setClash] = useState(left?.clash ?? []);
  const clashing = useRef(clash);
  const [failure, setFailure] = useState(left?.failure ?? null);
  // After a reset until the original is read, and while it is deleted.
  const [blocked, setBlocked] = useState(false);
  const blocking = useRef(false);
  const mounted = useRef(true);
  const [skill, setSkill] = useState("");
  const [command, setCommand] = useState("");

  const block = (on: boolean) => {
    blocking.current = on;
    setBlocked(on);
  };
  const setClashing = (fields: AgentField[]) => {
    if (fields.length === 0 && clashing.current.length === 0) return;
    clashing.current = fields;
    setClash(fields);
  };
  const show = (next: Agent) => {
    typed.current = next;
    setDraft(next);
    setClashing(
      clashing.current.filter((f) => !equal(next[f], saved.current[f])),
    );
  };
  const leaveText = (failure: Failure | null) => {
    const lost = !blocking.current && !same(typed.current, saved.current);
    setLeft(
      lost
        ? {
            typed: typed.current,
            saved: saved.current,
            clash: clashing.current,
            wanted: wanted.current,
            failure,
          }
        : null,
    );
  };

  const { submit, status } = useSerialSave<Op>(async (op, { isLatest }) => {
    let failure: Failure | null = null;
    try {
      if (op === "reset") {
        await agentWrite(resetAgent(id));
        wanted.current = false;
        // What was typed goes too; the list brings the original.
        setClashing([]);
        show(saved.current);
      } else if (op === "delete") {
        await agentWrite(deleteAgent(id));
      } else {
        await agentWrite(saveAgent(op.save, saved.current));
        saved.current = op.save;
        refusals.current = 0;
        if (isLatest()) wanted.current = false;
      }
      onWritten();
    } catch (e) {
      const { code, message } = toApiError(e);
      const refused = code === "agent_changed";
      if (refused) refusals.current++;
      if (isLatest()) {
        target.current = saved.current;
        // Once the file is read again; else the next blur sends it.
        wanted.current = refused && refusals.current < MOST_REFUSALS;
        failure = { message, saving: typeof op !== "string" };
        setFailure(failure);
        block(false);
      }
      if (refused) onWritten();
      throw e;
    } finally {
      if (!mounted.current) leaveText(failure);
    }
  });
  const send = (op: Op) => {
    setFailure(null);
    submit(op);
  };

  const save = () => {
    const next = typed.current;
    if (blocking.current || entry.error) return;
    if (nameError(next) || promptError(next)) return;
    if (clashing.current.length > 0) {
      wanted.current = true;
      return;
    }
    if (same(next, target.current)) return;
    target.current = next;
    wanted.current = true;
    send({ save: next });
  };
  /** The user is done with a field. */
  const commit = () => {
    refusals.current = 0;
    save();
  };

  /** The file was read: its changes and those made here are put together. */
  const adopt = () => {
    block(false);
    // One with an error only stands in for the file.
    if (entry.error) return;
    const theirs = entry.agent;
    const mine: AgentField[] = [];
    const both: AgentField[] = [];
    for (const f of FIELDS) {
      const now = typed.current[f];
      if (equal(now, theirs[f])) continue;
      const was = saved.current[f];
      const chosen =
        !equal(now, was) || (f === "access" && choseAccess.current);
      const asked = clashing.current.includes(f);
      if (chosen || asked) mine.push(f);
      if (asked || (chosen && !equal(theirs[f], was))) both.push(f);
    }
    const next = withFields(theirs, typed.current, mine);
    saved.current = theirs;
    target.current = theirs;
    choseAccess.current = false;
    setClashing(both);
    show(same(next, typed.current) ? typed.current : next);
    // It is in the file, or is about to be sent again, or asked about.
    if (mine.length === 0 || wanted.current)
      setFailure((f) => (f?.saving ? null : f));
    if (mine.length === 0) wanted.current = false;
    if (wanted.current) save();
  };
  const adoptRef = useRef(adopt);
  adoptRef.current = adopt;
  // biome-ignore lint/correctness/useExhaustiveDependencies: every reading is a new entry
  useEffect(() => adoptRef.current(), [entry]);

  const edit = (patch: Partial<Agent>) => {
    if (!blocking.current) show({ ...typed.current, ...patch });
  };
  const choose = (patch: Partial<Agent>) => {
    if (patch.access) choseAccess.current = true;
    edit(patch);
    commit();
  };
  const answer = (mine: boolean) => {
    const fields = clashing.current;
    setClashing([]);
    if (!mine) show(withFields(typed.current, saved.current, fields));
    commit();
  };
  const addSkill = () => {
    const name = skill.trim();
    setSkill("");
    if (name && !typed.current.skills.includes(name))
      choose({ skills: [...typed.current.skills, name] });
  };

  const badCommand = command.trim() !== "" && !COMMAND.test(command.trim());
  const addCommand = () => {
    const name = command.trim();
    if (badCommand) return;
    setCommand("");
    if (name && !typed.current.commands.includes(name))
      choose({ commands: [...typed.current.commands, name] });
  };

  // Leaving takes the field away without a blur.
  const leave = useRef(() => {});
  leave.current = () => {
    addSkill();
    addCommand();
    commit();
  };
  useEffect(() => {
    if (shown) return () => leave.current();
  }, [shown]);

  const close = useRef(() => {});
  close.current = () => leaveText(failure);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      close.current();
    };
  }, []);

  const ask = async (op: "reset" | "delete") => {
    const { name } = entry.agent;
    const sure = op === "reset" ? confirmResetAgent : confirmDeleteAgent;
    if (!(await sure(name))) return;
    block(true);
    send(op);
  };

  const onAddKey =
    (text: string, set: (text: string) => void, add: () => void) =>
    (e: KeyboardEvent) => {
      if (e.key === "Enter") {
        e.preventDefault();
        add();
      } else if (e.key === "Escape" && text) {
        e.preventDefault();
        set("");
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
      <SaveMark
        status={status === "error" ? "idle" : status}
        error={failure?.message}
      />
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
    <fieldset className="ag-form" hidden={!shown} disabled={blocked}>
      {clash.length > 0 && (
        <Clash fields={clash} theirs={saved.current} onAnswer={answer} />
      )}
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
      {draft.access === "commands" && (
        <fieldset className="ag-f">
          <legend>Commands that run its tests</legend>
          <div className="ag-chips">
            {draft.commands.map((name) => (
              <Chip
                key={name}
                name={name}
                onRemove={() =>
                  choose({
                    commands: draft.commands.filter((c) => c !== name),
                  })
                }
              />
            ))}
            <input
              className="ag-in ag-skill"
              aria-label="Add a command"
              aria-invalid={badCommand}
              placeholder="Add a command"
              value={command}
              onChange={(e) => setCommand(oneLine(e.target.value))}
              onKeyDown={onAddKey(command, setCommand, addCommand)}
              onBlur={addCommand}
            />
          </div>
          {badCommand ? (
            <div className="err-text">Plain words only, such as go test</div>
          ) : (
            <div className="muted">
              How a command begins; any arguments may follow. One that succeeds
              proves that tests passed, so list nothing else.
            </div>
          )}
        </fieldset>
      )}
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
            onKeyDown={onAddKey(skill, setSkill, addSkill)}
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
    </fieldset>
  );
}

/** Asks which of two changes of the same fields stays. */
function Clash({
  fields,
  theirs,
  onAnswer,
}: {
  fields: AgentField[];
  theirs: Agent;
  onAnswer: (mine: boolean) => void;
}) {
  const said = (f: AgentField): string => {
    switch (f) {
      case "name":
      case "prompt":
        return theirs[f];
      case "model":
        return [theirs.model.model, theirs.model.effort]
          .map((v) => v ?? "default")
          .join(" · ");
      case "access":
        return ACCESS.find(([a]) => a === theirs.access)?.[1] ?? "";
      case "commands":
        return theirs.commands.join(", ") || "none";
      case "skills":
        return theirs.skills.join(", ") || "none";
      case "mcp":
        return (
          SERVERS.filter(([s]) => theirs.mcp.includes(s))
            .map(([, name]) => name)
            .join("; ") || "none"
        );
    }
  };
  return (
    <div className="ag-clash" role="alert">
      <p>
        The file was changed too, in what you changed here. Yours is not saved
        until you choose. The file has:
      </p>
      <dl>
        {fields.map((f) => (
          <div key={f}>
            <dt>{FIELD_NAMES[f]}</dt>
            <dd>{said(f)}</dd>
          </div>
        ))}
      </dl>
      <div className="ag-acts">
        <button type="button" onClick={() => onAnswer(true)}>
          Keep mine
        </button>
        <button type="button" onClick={() => onAnswer(false)}>
          Take the file's
        </button>
      </div>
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
  const { access, commands, skills } = agent;
  useEffect(() => {
    if (!shown) return;
    let alive = true;
    agentFixedText({ ...latest.current, access, commands, skills }).then(
      (text) => alive && setAdded({ text }),
      (e) => alive && setAdded({ error: toApiError(e).message }),
    );
    return () => {
      alive = false;
    };
  }, [shown, access, commands, skills]);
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
