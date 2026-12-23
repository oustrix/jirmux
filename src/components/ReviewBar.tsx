import { useEffect, useRef, useState } from "react";
import {
  type ChatSummary,
  type Issue,
  listChats,
  newChat,
  sendChatMessage,
  type TaskRepo,
} from "../api";
import { chatLabel, titleOf } from "../chats";
import { confirmDeleteComments } from "../dialog";
import { showInDiff } from "../diffPlace";
import { toApiError } from "../errors";
import { plural } from "../plural";
import {
  type Comment,
  closeEditor,
  type Review,
  removeComments,
  reviewMessage,
  unsaved,
} from "../review";
import { currentNotes, scopeOf } from "../reviewNotes";
import { relativeTime } from "../time";
import { useKept } from "../useKept";
import { usePopup } from "../usePopup";
import ErrorBanner from "./ErrorBanner";

/** Kept while the user is elsewhere: a message must not be sent twice, nor
 * fail without a word. */
interface SendState {
  sending: boolean;
  error: string | null;
  /** The chat is open elsewhere; what the backend says about it. */
  asking: { id: string; why: string } | null;
}
const IDLE: SendState = { sending: false, error: null, asking: null };

interface Props {
  issue: Issue;
  repos: TaskRepo[];
  review: Review;
  /** The comments could not be stored. */
  unsaved: boolean;
  onChange: (change: (r: Review) => Review) => void;
  onOpenChat: (id: string) => void;
}

/** All comments of the task: a list to go to them, and sending to a chat. */
export default function ReviewBar({
  issue,
  repos,
  review,
  unsaved: notStored,
  onChange,
  onOpenChat,
}: Props) {
  const { comments, draft } = review;
  const [open, setOpen] = useState<"list" | "chats" | null>(null);
  const { root, button } = usePopup(open !== null, () => setOpen(null));
  const [chats, setChats] = useState<ChatSummary[] | null>(null);
  const [{ sending, error, asking }, setState] = useKept<SendState>(
    `review-send/${issue.key}`,
    IDLE,
  );
  const setError = (error: string | null) =>
    setState((s) => (s.sending ? s : { ...IDLE, error }));
  // Someone who left the tab is not taken to the chat.
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const unfinished = unsaved(review);
  if (comments.length === 0 && !unfinished) return null;

  const blocked =
    sending || unfinished || comments.length === 0 || !repos.length;

  const show = (c: Comment) => {
    setOpen(null);
    const repo = repos.find((r) => r.dir === c.dir);
    if (repo) showInDiff(issue.key, repo, scopeOf(c), c.path, c.id);
    // Its editor cannot be shown: at least it blocks nothing.
    else onChange(closeEditor);
  };
  const remove = (gone: Comment[]) => onChange((r) => removeComments(r, gone));
  const toggleChats = () => {
    setOpen(open === "chats" ? null : "chats");
    if (open === "chats") return;
    setState(IDLE);
    listChats(issue.key).then(setChats, (e) => setError(toApiError(e).message));
  };
  /** `null`: to a new chat. */
  const send = async (chat: string | null, anyway: boolean) => {
    setOpen(null);
    setState({ ...IDLE, sending: true });
    let id = chat;
    try {
      const notes = await currentNotes(issue.key, repos, comments);
      const folder = repos[0].path.slice(0, -repos[0].dir.length - 1);
      id ??= await newChat(issue.key);
      await sendChatMessage(id, issue, reviewMessage(notes, folder), anyway);
      remove(comments);
      setState(IDLE);
      if (alive.current) onOpenChat(id);
    } catch (e) {
      const { code, message } = toApiError(e);
      if (code === "open_elsewhere" && id)
        setState({ ...IDLE, asking: { id, why: message } });
      else setState({ ...IDLE, error: message });
    }
  };
  const removeAll = async () => {
    if (await confirmDeleteComments(comments.length)) remove(comments);
  };

  const files = new Set(comments.map((c) => `${c.dir}/${c.path}`)).size;
  return (
    <>
      {notStored && (
        <ErrorBanner message="The comments could not be stored: they are lost when jirmux quits. Send them, or delete some." />
      )}
      {error && (
        <ErrorBanner message={error} onDismiss={() => setError(null)} />
      )}
      {asking && (
        <div className="chat-note" role="alert">
          <span>
            <b>{asking.why}.</b>{" "}
            <span className="muted">
              Two places writing to one chat can mix up its history.
            </span>
          </span>
          <button type="button" onClick={() => setState(IDLE)}>
            Cancel
          </button>
          <button
            type="button"
            disabled={blocked}
            onClick={() => void send(asking.id, true)}
          >
            Send anyway
          </button>
        </div>
      )}
      <div className="send-bar" ref={root}>
        {comments.length > 0 && (
          <>
            <button
              type="button"
              ref={open === "list" ? button : null}
              aria-expanded={open === "list"}
              onClick={() => setOpen(open === "list" ? null : "list")}
            >
              {plural(comments.length, "comment")} ▾
            </button>
            <span className="muted">in {plural(files, "file")}</span>
            <button
              type="button"
              className="link"
              disabled={sending}
              onClick={() => void removeAll()}
            >
              Delete all
            </button>
          </>
        )}
        <span className="review-space" />
        {unfinished && draft && (
          <button type="button" className="link" onClick={() => show(draft)}>
            Unfinished comment
          </button>
        )}
        <button
          type="button"
          className="primary"
          ref={open === "chats" ? button : null}
          aria-expanded={open === "chats"}
          disabled={blocked}
          title={unfinished ? "Save or cancel the open comment first" : ""}
          onClick={toggleChats}
        >
          {sending ? "Sending…" : "Send to chat ▾"}
        </button>
        {open === "list" && (
          <div className="review-pop">
            {comments.map((c) => (
              <button
                type="button"
                key={c.id}
                disabled={!repos.some((r) => r.dir === c.dir)}
                onClick={() => show(c)}
              >
                <span>{c.text}</span>
                <small>
                  {c.dir}/{c.path}
                </small>
              </button>
            ))}
          </div>
        )}
        {open === "chats" && (
          <div className="review-pop chats-pop">
            {chats?.map((c) => (
              <button
                type="button"
                key={c.id}
                onClick={() => void send(c.id, false)}
              >
                <span>{titleOf(c)}</span>
                <small>
                  {c.state === "not_running"
                    ? relativeTime(c.last_activity)
                    : chatLabel(c.state, null)}
                </small>
              </button>
            ))}
            <button type="button" onClick={() => void send(null, false)}>
              <span>+ New chat</span>
            </button>
          </div>
        )}
      </div>
    </>
  );
}
