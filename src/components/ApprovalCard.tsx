import { type ReactNode, useEffect, useId, useRef } from "react";
import type {
  Carried,
  Decision,
  Part,
  Pick,
  PlaceCard,
  PlaceChoice,
  PlaceTree,
  WantedRepo,
} from "../api";
import {
  choose,
  joined,
  type Picks,
  pickedBase,
  pickedTree,
  pickOptions,
  placesLine,
} from "../pipeline";
import { plural } from "../plural";
import { keep, peek, useKept } from "../useKept";
import { ChooseDecisions } from "./Decisions";
import JiraHtml from "./JiraHtml";

/** What the user has chosen and written, but not sent. */
interface Draft {
  picks: Picks;
  /** The options chosen, by the version of the solution they are of. */
  options: { version?: number; picks: Pick[] } | null;
  writing: boolean;
  text: string;
}
const EMPTY: Draft = { picks: {}, options: null, writing: false, text: "" };

/** The card was answered: the next request must not find the old draft. Of a
 * solution sent back, the places stay chosen for the next one. */
export function forgetDraft(id: string, sentBack = false) {
  const picks = (sentBack && peek<Draft>(id)?.picks) || EMPTY.picks;
  keep(id, { ...EMPTY, picks });
}

/** What of an answer the user has not sent: options, also of an older solution,
 * or a reply, or only where the worktrees come from, which stays chosen when a
 * solution is sent back. */
export function begun(id: string): "answer" | "places" | null {
  const draft = peek<Draft>(id);
  if (!draft) return null;
  const { picks, options, writing, text } = draft;
  if (options !== null || (writing && text.trim() !== "")) return "answer";
  return Object.keys(picks).length > 0 ? "places" : null;
}

interface Props {
  /** Of the request, and the card's `key`: the draft is kept by it while the
   * user is elsewhere, until `forgetDraft`. */
  id: string;
  title: string;
  meta?: string;
  /** Left out by what makes no worktrees. */
  cards?: PlaceCard[];
  /** Those that need no worktree any more: the agent is sent them all. */
  kept?: WantedRepo[];
  html?: string | null;
  /** In place of what a solution consists of. */
  body?: ReactNode;
  questions?: string[];
  parts?: Part[];
  decisions?: Decision[] | null;
  /** The choices the decisions start from, and those that found no place. */
  carried?: Carried | null;
  /** Why it was not accepted without the user. */
  hold?: string | null;
  /** What follows once the worktrees are there: "starts Implementer". */
  then: string;
  /** What is asked about. */
  noun?: string;
  busy: boolean;
  approve: string;
  onApprove: (choices: PlaceChoice[], picks: Pick[]) => void;
  /** The other answer, in words. */
  reply?: {
    label: string;
    hint: string;
    needed: boolean;
    /** With the options chosen of the decisions shown. */
    onSend: (text: string, picks: Pick[]) => void;
  };
  /** Of the solution, and the one the user saw first on this card. */
  version?: number;
  opened?: number;
  onOpened?: (version: number) => void;
  /** More buttons. */
  children?: ReactNode;
}

/** Asks the user for worktrees: of a solution, an offered one, or a step that
 * needs one more repository. A research is asked about without any. */
export default function ApprovalCard(p: Props) {
  const { cards = [], kept = [], busy, reply, noun = "solution" } = p;
  const line = useId();
  const [draft, setDraft] = useKept<Draft>(p.id, EMPTY);
  // While an answer is on its way, what was sent stays on the screen.
  const shown = useRef(draft);
  if (!busy) shown.current = draft;
  const { picks, writing, text } = shown.current;
  const change = (what: Partial<Draft>) =>
    setDraft((old) => ({ ...old, ...what }));
  const { version, opened, onOpened } = p;
  useEffect(() => {
    // Not while the solution that was just answered is still here.
    if (!busy && version !== undefined && opened === undefined)
      onOpened?.(version);
  }, [busy, version, opened, onOpened]);

  const answers = cards.map((c) => choose(c, picks));
  const choices = answers.flatMap((a) => ("choice" in a ? [a.choice] : []));
  const decisions = p.decisions ?? [];
  const { options } = shown.current;
  // A decision of another version may be another one under the same number.
  const chosen =
    options && options.version === version
      ? options.picks
      : (p.carried?.picks ?? []);
  // The draft outlives the card, `opened` does not.
  const dropped = options !== null && options.version !== version;
  const going = dropped ? [] : (options?.picks ?? []);
  const decided = pickOptions(decisions, chosen);
  const problem =
    "problem" in decided
      ? decided.problem
      : answers.flatMap((a) => ("problem" in a ? [a.problem] : []))[0];
  // Null: the default again.
  const pick = (what: string, value: string | null) =>
    setDraft((old) => {
      const { [what]: _, ...others } = old.picks;
      const picks = value === null ? others : { ...others, [what]: value };
      return { ...old, picks };
    });

  return (
    <section className="pl-panel needs_you" aria-label={p.title}>
      <div className="pl-top">
        <h3>{p.title}</h3>
        {p.meta && <span className="muted">{p.meta}</span>}
      </div>
      <div className="pl-acts">
        <button
          type="button"
          className="primary"
          aria-describedby={line}
          disabled={busy || problem !== undefined}
          onClick={() =>
            "picks" in decided && p.onApprove(choices, decided.picks)
          }
        >
          {p.approve}
        </button>
        {reply && !writing && (
          <button
            type="button"
            disabled={busy}
            onClick={() => change({ writing: true })}
          >
            {reply.label}…
          </button>
        )}
        {p.children}
        <span id={line} className={problem ? "pl-err" : "muted"}>
          {problem ?? (p.cards ? `${placesLine(p.cards)}, ${p.then}` : p.then)}
        </span>
      </div>
      {opened !== undefined && opened !== version && (
        <p className="pl-warn" role="status">
          The {noun} has changed since you opened it
        </p>
      )}
      {dropped && (
        <p className="pl-warn" role="status">
          The options you chose for the solution before are not taken over
        </p>
      )}
      {reply && writing && (
        <form
          className="pl-reply"
          onSubmit={(e) => {
            e.preventDefault();
            reply.onSend(text.trim(), going);
          }}
        >
          <textarea
            aria-label={reply.hint}
            placeholder={reply.hint}
            autoFocus
            value={text}
            disabled={busy}
            onChange={(e) => change({ text: e.target.value })}
            onKeyDown={(e) => {
              if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
              // Never leaves the task, nor drops what is written.
              e.preventDefault();
              change({ writing: false });
            }}
          />
          {going.length > 0 && (
            <p className="muted">The options you chose go with it</p>
          )}
          <div className="pl-acts">
            <button
              type="submit"
              disabled={busy || (reply.needed && text.trim() === "")}
            >
              {reply.label}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => change({ writing: false })}
            >
              Cancel
            </button>
          </div>
        </form>
      )}
      {p.hold && (
        <p className="pl-warn">{`Not accepted by itself: ${p.hold}`}</p>
      )}
      {p.carried?.lost.map((choice) => (
        <p key={choice} className="pl-warn">{`You had chosen: ${choice}`}</p>
      ))}
      {!!p.questions?.length && <Questions all={p.questions} />}
      <ChooseDecisions
        decisions={decisions}
        picks={chosen}
        busy={busy}
        onPick={(pick) => {
          const others = chosen.filter((o) => o.decision !== pick.decision);
          change({ options: { version, picks: [...others, pick] } });
        }}
      />
      {p.body}
      {p.html && <JiraHtml html={p.html} />}
      {!!p.parts?.length && <Parts all={p.parts} />}
      {cards.length + kept.length > 0 && (
        <>
          <h4>Worktrees</h4>
          <table className="pl-table">
            <tbody>
              {cards.map((c) => (
                <PlaceRow
                  key={c.repo}
                  card={c}
                  picks={picks}
                  busy={busy}
                  onPick={pick}
                />
              ))}
              {kept.map(({ name, why }) => (
                <tr key={name}>
                  <RepoCell name={name} why={why} />
                  <td colSpan={2} className="muted">
                    the factory works there already
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}

/** How a large task is divided: each part is sent to its agent as it stands here. */
export function Parts({ all }: { all: Part[] }) {
  return (
    <>
      <h4>Parts, each by an agent of its own</h4>
      <table className="pl-table">
        <tbody>
          {all.map(({ repo, does, after }) => (
            <tr key={repo}>
              <td>
                <b>{repo}</b>
              </td>
              <td className="pl-does">{does}</td>
              <td className="muted">
                {after.length > 0 ? `after ${joined(after)}` : "at once"}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

export function Questions({ all }: { all: string[] }) {
  return (
    <>
      <h4>Questions to answer first</h4>
      <ul>
        {all.map((q, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: an agent may ask the same twice
          <li key={i}>{q}</li>
        ))}
      </ul>
    </>
  );
}

/** What keeps a worktree from being used, if anything. */
const trouble = (t: PlaceTree) =>
  t.branch === "detached"
    ? "on no branch"
    : t.uncommitted > 0
      ? plural(t.uncommitted, "uncommitted file")
      : "";

const RepoCell = ({ name, why }: WantedRepo) => (
  <td>
    <b>{name}</b>
    {why && <div className="muted">{why}</div>}
  </td>
);

function PlaceRow({
  card: { repo, why, state },
  picks,
  busy,
  onPick,
}: {
  card: PlaceCard;
  picks: Picks;
  busy: boolean;
  onPick: (what: string, value: string | null) => void;
}) {
  const name = <RepoCell name={repo} why={why} />;
  if (state.kind === "problem")
    return (
      <tr>
        {name}
        <td colSpan={2} className="pl-err">
          {state.message}
        </td>
      </tr>
    );
  if (state.kind === "there") {
    const tree = pickedTree(repo, state.trees, picks);
    return (
      <tr>
        {name}
        <td>
          {state.trees.length > 1 ? (
            <select
              aria-label={`Worktree of ${repo}`}
              value={tree?.dir ?? ""}
              disabled={busy}
              onChange={(e) => onPick(`dir/${repo}`, e.target.value)}
            >
              <option value="" disabled>
                Choose a worktree…
              </option>
              {state.trees.map((t) => (
                <option key={t.dir} value={t.dir}>
                  {[t.dir, t.branch, trouble(t)].filter(Boolean).join(" · ")}
                </option>
              ))}
            </select>
          ) : (
            <>
              already there, branch <code>{tree?.branch}</code>
            </>
          )}
        </td>
        <td className="pl-err">{tree && trouble(tree)}</td>
      </tr>
    );
  }
  const { plan } = state;
  return (
    <tr>
      {name}
      <td>
        {plan.kind === "AddExistingBranch" ? "new, of the" : "new,"} branch{" "}
        <code>{"branch" in plan && plan.branch}</code>
        {plan.kind === "AddExistingBranch" && " that is there"}
      </td>
      <td>
        {plan.kind === "AddNewBranch" && (
          <label>
            from{" "}
            <select
              aria-label={`Branch to start from in ${repo}`}
              value={pickedBase(repo, plan, picks) ?? ""}
              disabled={busy}
              onChange={({ target: { value } }) =>
                onPick(`base/${repo}`, value === plan.base ? null : value)
              }
            >
              <option value="" disabled>
                Choose a branch…
              </option>
              {plan.local_branches.map((b) => (
                <option key={b}>{b}</option>
              ))}
            </select>
          </label>
        )}
      </td>
    </tr>
  );
}
