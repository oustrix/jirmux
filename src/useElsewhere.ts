import { chatsElsewhere } from "./api";
import { usePoll } from "./usePoll";
import { useVisible } from "./useVisible";

const POLL_MS = 5_000;

/** The chats open in another process, by id. */
export const useElsewhere = () =>
  usePoll(chatsElsewhere, POLL_MS, { active: useVisible() }).data;
