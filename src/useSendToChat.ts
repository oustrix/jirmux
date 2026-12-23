import { useEffect, useRef } from "react";
import { type Issue, newChat, sendChatMessage } from "./api";
import { toApiError } from "./errors";
import { useKept } from "./useKept";

/** Kept while the user is elsewhere: a message must not be sent twice, nor
 * fail without a word. */
interface SendState {
  sending: boolean;
  error: string | null;
  /** The chat is open elsewhere; what the backend says about it. */
  asking: { id: string; why: string } | null;
}
const IDLE: SendState = { sending: false, error: null, asking: null };

/**
 * Sends one message to a chat of the task. `onSent` is always told, `onOpen`
 * only when the user is still here: someone who left is not taken to the chat.
 * `stateKey` names what is sent.
 */
export function useSendToChat({
  stateKey,
  issue,
  message,
  onSent,
  onOpen,
}: {
  stateKey: string;
  issue: Issue;
  message: () => string | Promise<string>;
  onSent?: () => void;
  onOpen: (id: string) => void;
}) {
  const [state, setState] = useKept<SendState>(stateKey, IDLE);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  /** `null`: to a new chat. */
  const send = async (chat: string | null, anyway = false) => {
    setState({ ...IDLE, sending: true });
    let id = chat;
    try {
      const text = await message();
      id ??= await newChat(issue.key);
      await sendChatMessage(id, issue, text, anyway);
      onSent?.();
      setState(IDLE);
      if (alive.current) onOpen(id);
    } catch (e) {
      const { code, message } = toApiError(e);
      if (code === "open_elsewhere" && id)
        setState({ ...IDLE, asking: { id, why: message } });
      else setState({ ...IDLE, error: message });
    }
  };
  const setError = (error: string | null) =>
    setState((s) => (s.sending ? s : { ...IDLE, error }));
  return { ...state, send, setError, reset: () => setState(IDLE) };
}

export type SendToChat = ReturnType<typeof useSendToChat>;
