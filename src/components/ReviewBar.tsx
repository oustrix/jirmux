import { useState } from "react";
import type { Issue, TaskRepo } from "../api";
import { confirmDeleteComments } from "../dialog";
import { showInDiff } from "../diffPlace";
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
import { usePopup } from "../usePopup";
import { useSendToChat } from "../useSendToChat";
import { ChatPicker, SendTrouble } from "./ChatPicker";
import ErrorBanner from "./ErrorBanner";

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
  const remove = (gone: Comment[]) => onChange((r) => removeComments(r, gone));
  const to = useSendToChat({
    stateKey: `review-send/${issue.key}`,
    issue,
    message: async () => {
      const notes = await currentNotes(issue.key, repos, comments);
      const folder = repos[0].path.slice(0, -repos[0].dir.length - 1);
      return reviewMessage(notes, folder);
    },
    onSent: () => remove(comments),
    onOpen: onOpenChat,
  });
  const { sending } = to;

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
  const toggleChats = () => {
    setOpen(open === "chats" ? null : "chats");
    if (open !== "chats") to.reset();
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
      <SendTrouble to={to} blocked={blocked} />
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
          <ChatPicker
            taskKey={issue.key}
            onPick={(id) => {
              setOpen(null);
              void to.send(id);
            }}
            onError={to.setError}
          />
        )}
      </div>
    </>
  );
}
