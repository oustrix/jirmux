import { Fragment, memo, useState } from "react";
import {
  type Answer,
  answerChatRequest,
  type ChatItem,
  type Question,
} from "../api";
import { toApiError } from "../errors";
import { useKept } from "../useKept";
import ErrorBanner from "./ErrorBanner";
import JiraHtml from "./JiraHtml";

type Item = Extract<ChatItem, { kind: "request" }>;

/** What Claude waits for the user to decide; one line once it is decided. */
export default memo(function ChatRequest({
  chatId,
  item,
}: {
  chatId: string;
  item: Item;
}) {
  return item.open ? (
    <OpenRequest chatId={chatId} item={item} />
  ) : (
    <ClosedRequest item={item} />
  );
});

function ClosedRequest({ item: { request: r, answer } }: { item: Item }) {
  const said = answer ?? "Not answered";
  if (r.kind === "plan") {
    return (
      <details className="chat-group">
        <summary>Plan · {said}</summary>
        <JiraHtml html={r.html} className="chat-text" />
      </details>
    );
  }
  const about =
    r.kind === "permission"
      ? r.detail
      : answer === null && r.questions.map((q) => q.question).join(" ");
  return (
    <div className="chat-answered">{about ? `${said}: ${about}` : said}</div>
  );
}

function OpenRequest({ chatId, item }: { chatId: string; item: Item }) {
  const [sent, setSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const r = item.request;

  const answer = (a: Answer) => {
    if (sent) return;
    setSent(true);
    setError(null);
    answerChatRequest(chatId, item.id, a)
      .catch((e) => setError(toApiError(e).message))
      // By now the request is closed, unless the answer failed.
      .finally(() => setSent(false));
  };

  const draftKey = `answer/${chatId}/${item.id}`;
  return (
    <div className="chat-request">
      {error && <ErrorBanner message={error} />}
      {r.kind === "permission" && (
        <>
          <h4>
            {r.tool === "Bash"
              ? "Claude wants to run a command"
              : `Claude wants to use ${r.tool}`}
          </h4>
          <pre>{r.detail}</pre>
          {r.description && r.description !== r.detail && (
            <div className="muted">{r.description}</div>
          )}
          <div className="request-buttons">
            <button
              type="button"
              className="primary"
              disabled={sent}
              onClick={() => answer({ kind: "allow" })}
            >
              Allow
            </button>
            {r.rules.length > 0 && (
              <button
                type="button"
                disabled={sent}
                onClick={() => answer({ kind: "allow_in_chat" })}
              >
                Allow in this chat
              </button>
            )}
            <button
              type="button"
              disabled={sent}
              onClick={() => answer({ kind: "deny" })}
            >
              Deny
            </button>
          </div>
          {r.rules.length > 0 && (
            <div className="muted request-rules">
              In this chat, no more questions about{" "}
              {r.rules.map((rule, i) => (
                <Fragment key={rule}>
                  {i > 0 && ", "}
                  <code>{rule}</code>
                </Fragment>
              ))}
            </div>
          )}
        </>
      )}
      {r.kind === "questions" && (
        <Questions
          questions={r.questions}
          draftKey={draftKey}
          sent={sent}
          onAnswer={(answers) => answer({ kind: "answers", answers })}
        />
      )}
      {r.kind === "plan" && (
        <Plan html={r.html} draftKey={draftKey} sent={sent} onAnswer={answer} />
      )}
    </div>
  );
}

interface Choice {
  labels: string[];
  other: boolean;
  text: string;
}
const EMPTY: Choice = { labels: [], other: false, text: "" };

const choiceText = (c: Choice) =>
  [...c.labels, ...(c.other ? [c.text.trim()] : [])].join(", ");
const isAnswered = (c: Choice) =>
  (c.labels.length > 0 || c.other) && (!c.other || c.text.trim() !== "");

function Questions({
  questions,
  draftKey,
  sent,
  onAnswer,
}: {
  questions: Question[];
  draftKey: string;
  sent: boolean;
  onAnswer: (answers: Record<string, string>) => void;
}) {
  const [draft, setDraft] = useKept<Choice[]>(draftKey, []);
  const at = (i: number) => draft[i] ?? EMPTY;
  const change = (i: number, c: Partial<Choice>) =>
    setDraft(questions.map((_, n) => (n === i ? { ...at(n), ...c } : at(n))));

  return (
    <>
      {questions.map((q, i) => {
        const c = at(i);
        const type = q.multi ? "checkbox" : "radio";
        const pick = (label: string) => {
          if (!q.multi) change(i, { labels: [label], other: false });
          else if (c.labels.includes(label))
            change(i, { labels: c.labels.filter((l) => l !== label) });
          // In the order they are offered, whatever the order of clicks.
          else
            change(i, {
              labels: q.options
                .map((o) => o.label)
                .filter((l) => l === label || c.labels.includes(l)),
            });
        };
        return (
          <fieldset key={q.question}>
            <legend>
              {q.question}
              {q.multi && <span className="muted"> several answers</span>}
            </legend>
            {q.options.map((o) => (
              <label className="request-option" key={o.label}>
                <input
                  type={type}
                  name={`${draftKey}/${i}`}
                  checked={c.labels.includes(o.label)}
                  onChange={() => pick(o.label)}
                />
                <span>
                  {o.label}
                  {o.description && <small>{o.description}</small>}
                </span>
              </label>
            ))}
            <div className="request-option">
              <input
                type={type}
                name={`${draftKey}/${i}`}
                aria-label="Other"
                checked={c.other}
                onChange={() =>
                  change(
                    i,
                    q.multi ? { other: !c.other } : { labels: [], other: true },
                  )
                }
              />
              <input
                type="text"
                aria-label={`Your answer to: ${q.question}`}
                placeholder="Other…"
                value={c.text}
                onChange={(e) =>
                  change(i, {
                    text: e.target.value,
                    other: true,
                    ...(!q.multi && { labels: [] }),
                  })
                }
              />
            </div>
          </fieldset>
        );
      })}
      <div className="request-buttons">
        <button
          type="button"
          className="primary"
          disabled={sent || !questions.every((_, i) => isAnswered(at(i)))}
          onClick={() =>
            onAnswer(
              Object.fromEntries(
                questions.map((q, i) => [q.question, choiceText(at(i))]),
              ),
            )
          }
        >
          Send answers
        </button>
      </div>
    </>
  );
}

function Plan({
  html,
  draftKey,
  sent,
  onAnswer,
}: {
  html: string;
  draftKey: string;
  sent: boolean;
  onAnswer: (a: Answer) => void;
}) {
  const [comment, setComment] = useKept(draftKey, "");
  return (
    <>
      <h4>Claude has a plan</h4>
      <JiraHtml html={html} className="chat-text" />
      <textarea
        rows={2}
        aria-label="What to change in the plan"
        placeholder="What to change, to send the plan back…"
        value={comment}
        onChange={(e) => setComment(e.target.value)}
      />
      <div className="request-buttons">
        <button
          type="button"
          className="primary"
          disabled={sent}
          onClick={() => onAnswer({ kind: "approve" })}
        >
          Approve
        </button>
        <button
          type="button"
          disabled={sent || !comment.trim()}
          onClick={() => onAnswer({ kind: "send_back", comment })}
        >
          Send back
        </button>
      </div>
    </>
  );
}
