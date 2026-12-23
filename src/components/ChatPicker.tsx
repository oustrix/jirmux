import { useEffect, useRef, useState } from "react";
import { type ChatSummary, listChats } from "../api";
import { chatLabel, titleOf } from "../chats";
import { toApiError } from "../errors";
import { relativeTime } from "../time";
import type { SendToChat } from "../useSendToChat";
import ErrorBanner from "./ErrorBanner";

/** The task's chats and a new one, in a popup. */
export function ChatPicker({
  taskKey,
  onPick,
  onError,
}: {
  taskKey: string;
  /** `null`: a new chat. */
  onPick: (id: string | null) => void;
  onError: (message: string) => void;
}) {
  const [chats, setChats] = useState<ChatSummary[] | null>(null);
  const failed = useRef(onError);
  failed.current = onError;
  useEffect(() => {
    let here = true;
    listChats(taskKey).then(
      (c) => here && setChats(c),
      (e) => here && failed.current(toApiError(e).message),
    );
    return () => {
      here = false;
    };
  }, [taskKey]);
  return (
    <div className="review-pop chats-pop">
      {chats?.map((c) => (
        <button type="button" key={c.id} onClick={() => onPick(c.id)}>
          <span>{titleOf(c)}</span>
          <small>
            {c.state === "not_running"
              ? relativeTime(c.last_activity)
              : chatLabel(c.state, null)}
          </small>
        </button>
      ))}
      <button type="button" onClick={() => onPick(null)}>
        <span>+ New chat</span>
      </button>
    </div>
  );
}

/** What stands in the way of a message: an error, or a chat open elsewhere. */
export function SendTrouble({
  to,
  blocked = false,
}: {
  to: SendToChat;
  blocked?: boolean;
}) {
  const { error, asking } = to;
  return (
    <>
      {error && (
        <ErrorBanner message={error} onDismiss={() => to.setError(null)} />
      )}
      {asking && (
        <div className="chat-note" role="alert">
          <span>
            <b>{asking.why}.</b>{" "}
            <span className="muted">
              Two places writing to one chat can mix up its history.
            </span>
          </span>
          <button type="button" onClick={to.reset}>
            Cancel
          </button>
          <button
            type="button"
            disabled={blocked}
            onClick={() => void to.send(asking.id, true)}
          >
            Send anyway
          </button>
        </div>
      )}
    </>
  );
}
