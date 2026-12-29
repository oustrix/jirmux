import { useState } from "react";
import type { ResearchPoint, ResearchView } from "../api";
import { draftKey } from "../chats";
import { copyRich } from "../clipboard";
import { toApiError } from "../errors";
import { keep, peek } from "../useKept";
import JiraHtml from "./JiraHtml";

/** Begins a message about the point in the chat, after what is typed there. */
export function draftAbout(chat: string, { id, question }: ResearchPoint) {
  const old = (peek<string>(draftKey(chat)) ?? "").trimEnd();
  const about = `About point ${id} ("${question}"): `;
  keep(draftKey(chat), old === "" ? about : `${old}\n\n${about}`);
}

/** A line of text whose `code` is shown as such. */
function Line({ text }: { text: string }) {
  return text.split(/`([^`]+)`/).map((part, i) =>
    // biome-ignore lint/suspicious/noArrayIndexKey: the parts have no other name
    i % 2 === 1 ? <code key={i}>{part}</code> : part,
  );
}

/** What an Analyst has found, the open points first. */
export default function ResearchBody({
  research,
  onDiscuss,
}: {
  research: ResearchView;
  /** Without it there is no chat to talk in. */
  onDiscuss?: (point: ResearchPoint) => void;
}) {
  const { points, text_html } = research;
  const open = points.filter((p) => p.agreed === "");
  const settled = points.filter((p) => p.agreed !== "");
  return (
    <>
      {open.length > 0 && <h4>To discuss</h4>}
      {open.map((p) => (
        <section
          key={p.id}
          className="pl-decision"
          aria-label={`Point ${p.id}`}
        >
          <div className="pl-top">
            <b>
              {`${p.id}. `}
              <Line text={p.question} />
            </b>
            {onDiscuss && (
              <button type="button" onClick={() => onDiscuss(p)}>
                Discuss
              </button>
            )}
          </div>
          {p.known && (
            <p>
              <Line text={p.known} />
            </p>
          )}
          {p.options.length > 0 && (
            <ul>
              {p.options.map((o, i) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: an agent may offer the same twice
                <li key={i}>
                  <Line text={o} />
                </li>
              ))}
            </ul>
          )}
          {p.recommended && (
            <p className="muted">
              Recommended: <Line text={p.recommended} />
            </p>
          )}
        </section>
      ))}
      {settled.length > 0 && (
        <>
          <h4>Settled</h4>
          <ul>
            {settled.map((p) => (
              <li key={p.id}>
                {`${p.id}. `}
                <Line text={p.question} />{" "}
                <b>
                  <Line text={p.agreed} />
                </b>
              </li>
            ))}
          </ul>
        </>
      )}
      <h4>How it works now</h4>
      <JiraHtml html={text_html} />
      <ForJira research={research} />
    </>
  );
}

/** The text of the issue, to be pasted there by hand. */
export function ForJira({ research }: { research: ResearchView }) {
  const { summary_html, summary_wiki } = research;
  // What was copied: another text is not on the clipboard yet.
  const [copied, setCopied] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const copy = () => {
    setError(null);
    copyRich(summary_wiki, summary_html).then(
      () => setCopied(summary_wiki),
      (e) => setError(toApiError(e).message),
    );
  };
  return (
    <>
      <h4>For Jira</h4>
      <div className="pl-acts">
        <button type="button" onClick={copy}>
          {copied === summary_wiki ? "Copied" : "Copy"}
        </button>
        <span className={error ? "pl-err" : "muted"} role="status">
          {error ? `Not copied: ${error}` : "Paste it into the issue"}
        </span>
      </div>
      <JiraHtml html={summary_html} />
    </>
  );
}
