import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type AnalysisState,
  type ChatSummary,
  chatsElsewhere,
  createWorktree,
  deleteChat,
  getAnalysisState,
  type Issue,
  listChats,
  listTaskRepos,
  newChat,
  onAnalysisProgress,
  onChatUpdate,
  planWorktree,
  type Repo,
  type TaskRepo,
  type WorktreePlan,
} from "../api";
import { atWork, openChatKey, titleOf } from "../chats";
import { confirmDeleteChat, showChatMenu } from "../dialog";
import { DiffLink, fileOf } from "../diffLink";
import { toApiError } from "../errors";
import { plural } from "../plural";
import { pushRecent } from "../recentRepos";
import { relativeTime } from "../time";
import { useKept } from "../useKept";
import { usePoll } from "../usePoll";
import { useSessionsChanged } from "../useSessionsChanged";
import { useTauriEvent } from "../useTauriEvent";
import { useVisible } from "../useVisible";
import ChatView from "./ChatView";
import ConfirmWorktree from "./ConfirmWorktree";
import ErrorBanner from "./ErrorBanner";
import RepoPicker from "./RepoPicker";

const ELSEWHERE_POLL_MS = 5_000;

interface Props {
  issue: Issue;
  /** `path` is inside the repository. */
  onOpenDiff: (repo: TaskRepo, path: string) => void;
}

/** The task's chats beside the open one, and the repositories they work in. */
export default function ChatsTab({ issue, onOpenDiff }: Props) {
  const key = issue.key;
  const [chats, setChats] = useState<ChatSummary[] | null>(null);
  const [repos, setRepos] = useState<TaskRepo[]>([]);
  const [open, setOpen] = useKept<string | null>(openChatKey(key), null);
  // What is open when a delete or a load ends.
  const openNow = useRef(open);
  openNow.current = open;
  const [error, setError] = useState<string | null>(null);
  /** The chat to show was not there: a step of the pipeline keeps the id of a
   * deleted one. */
  const [lost, setLost] = useState(false);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  const [pending, setPending] = useState<{
    repo: Repo;
    plan: WorktreePlan;
  } | null>(null);
  const elsewhere = usePoll(chatsElsewhere, ELSEWHERE_POLL_MS, {
    active: useVisible(),
  }).data;

  // The analysis's repositories, shown even when it is outdated: an old
  // hint beats none. Best-effort: without it the picker works as before.
  // A progress event carries the whole state and wins over a slower load.
  const [analysis, setAnalysis] = useState<AnalysisState | null>(null);
  const heard = useRef(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    getAnalysisState(key)
      .then((s) => alive.current && !heard.current && setAnalysis(s))
      .catch(() => {});
    return () => {
      alive.current = false;
    };
  }, [key]);
  useTauriEvent(onAnalysisProgress, (s) => {
    if (s.key !== key) return;
    heard.current = true;
    setAnalysis(s);
  });

  const reqId = useRef(0);
  const load = useCallback(() => {
    const id = ++reqId.current;
    const current = () => alive.current && id === reqId.current;
    listChats(key)
      .then((c) => {
        if (!current()) return;
        setChats(c);
        // Deleted, here or while the tab was left.
        const open = openNow.current;
        if (open !== null && !c.some((x) => x.id === open)) {
          setOpen(null);
          setLost(true);
        }
      })
      .catch((e) => current() && setError(toApiError(e).message));
    listTaskRepos(key)
      .then((r) => {
        if (!current()) return;
        // The same ones: the feed is not drawn again.
        setRepos((old) =>
          JSON.stringify(old) === JSON.stringify(r) ? old : r,
        );
      })
      .catch(() => {});
  }, [key, setOpen]);
  useEffect(load, [load]);
  useSessionsChanged(load);
  useTauriEvent(onChatUpdate, (u) => {
    const known = chats?.find((c) => c.id === u.id);
    if (!known || known.state === u.meta.state) return;
    setChats((all) =>
      (all ?? []).map((c) =>
        c.id === u.id ? { ...c, state: u.meta.state } : c,
      ),
    );
    load();
  });

  const list = useRef<HTMLDivElement>(null);
  const adding = picking || pending !== null;
  // Escape closes what is open here, else goes from the chat to its row. It
  // never leaves the task or stops Claude. On the document: runs after the
  // components inside, which may take the key, and before TaskView's listener
  // on the window. A layout effect: a key pressed right after a dialog appeared
  // must not meet the listener that does not know of it yet.
  useLayoutEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      // It is for the dialog on top.
      if (document.querySelector("dialog[open]")) return;
      if (pending) setPending(null);
      else if (picking) setPicking(false);
      else
        list.current
          ?.querySelector<HTMLElement>('[aria-current="true"]')
          ?.focus();
      e.preventDefault();
    };
    document.addEventListener("keydown", h);
    return () => document.removeEventListener("keydown", h);
  }, [pending, picking]);

  const run = async (fn: () => Promise<unknown>) => {
    setError(null);
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      if (alive.current) setError(toApiError(e).message);
    } finally {
      if (alive.current) setBusy(false);
    }
  };

  const show = (id: string) => {
    setPicking(false);
    setPending(null);
    setOpen(id);
  };
  const create = () =>
    run(async () => {
      const id = await newChat(key);
      if (!alive.current) return;
      show(id);
      load();
    });

  const remove = (c: ChatSummary) =>
    run(async () => {
      if (atWork(c.state)) throw new Error("Stop the chat before deleting it");
      const running = c.state !== "not_running";
      if (!(await confirmDeleteChat(titleOf(c), running))) return;
      await deleteChat(c.id);
      if (!alive.current) return;
      if (openNow.current === c.id) setOpen(null);
      setLost(false);
      setChats((all) => all?.filter((x) => x.id !== c.id) ?? null);
    });
  const menu = (c: ChatSummary) =>
    showChatMenu(() => void remove(c)).catch(
      (e) => alive.current && setError(toApiError(e).message),
    );

  const pick = (repo: Repo) =>
    run(async () => {
      const plan = await planWorktree(key, repo.path);
      if (alive.current) setPending({ repo, plan });
    });

  const confirm = (base: string | null) => {
    if (!pending) return;
    const { repo, plan } = pending;
    return run(async () => {
      try {
        await createWorktree(key, repo.path, base ?? undefined, plan);
      } catch (e) {
        if (toApiError(e).code === "plan_changed") {
          // Plan changed under us: re-plan and re-show the dialog.
          const fresh = await planWorktree(key, repo.path);
          if (alive.current) setPending({ repo, plan: fresh });
        } else if (alive.current) {
          setPending(null);
          load();
        }
        throw e;
      }
      if (!alive.current) return;
      pushRecent(repo.path);
      setPending(null);
      setPicking(false);
      load();
    });
  };

  const existing = useMemo(
    () => repos.map((r) => r.repo.split("/").at(-1) ?? r.dir),
    [repos],
  );
  const diffLink = useCallback(
    (file: string) => {
      const at = fileOf(file, repos);
      return at && (() => onOpenDiff(at.repo, at.path));
    },
    [repos, onOpenDiff],
  );
  const current = chats?.find((c) => c.id === open);

  return (
    <div className="chats" data-no-swipe={adding ? "" : undefined}>
      <div className="chat-list" ref={list}>
        <button
          type="button"
          className="new-chat"
          disabled={busy}
          onClick={create}
        >
          + New chat
        </button>
        {chats === null && !error && <div className="muted">Loading…</div>}
        {chats === null && error && (
          <button
            type="button"
            onClick={() => {
              setError(null);
              load();
            }}
          >
            Retry
          </button>
        )}
        {chats?.map((c) => (
          <button
            type="button"
            className="chat-row"
            key={c.id}
            aria-current={c.id === open}
            onClick={() => show(c.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              void menu(c);
            }}
          >
            <div className="chat-row-title">
              {c.state !== "not_running" && (
                <span className={`chat-dot ${c.state}`} />
              )}
              {titleOf(c)}
            </div>
            <div className="chat-row-meta">
              {[
                relativeTime(c.last_activity),
                c.user_messages > 0 && `${c.user_messages} msg`,
              ]
                .filter(Boolean)
                .join(" · ")}
              {elsewhere?.[c.id] && (
                <span className="chat-elsewhere">
                  {elsewhere[c.id] === "terminal"
                    ? "open in a terminal"
                    : "open elsewhere"}
                </span>
              )}
            </div>
          </button>
        ))}
        <details className="chat-repos">
          <summary>
            {plural(repos.length, "repository", "repositories")}
          </summary>
          {repos.map((r) => (
            <div key={r.dir} title={r.path}>
              {r.dir}
            </div>
          ))}
          <button
            type="button"
            disabled={busy}
            onClick={() => setPicking(true)}
          >
            + Add…
          </button>
        </details>
      </div>

      <div className={`chat-pane ${adding ? "adding" : ""}`}>
        {error && (
          <ErrorBanner message={error} onDismiss={() => setError(null)} />
        )}
        {pending ? (
          <ConfirmWorktree
            plan={pending.plan}
            busy={busy}
            onConfirm={confirm}
            onClose={() => setPending(null)}
          />
        ) : picking ? (
          <RepoPicker
            existing={existing}
            suggested={analysis?.repos}
            outdated={analysis?.outdated}
            disabled={busy}
            onPick={pick}
            onCancel={() => setPicking(false)}
            onError={setError}
          />
        ) : open ? (
          <DiffLink value={diffLink}>
            <ChatView
              key={open}
              id={open}
              issue={issue}
              title={current ? titleOf(current) : "New chat"}
              elsewhere={elsewhere?.[open]}
            />
          </DiffLink>
        ) : (
          <div className="placeholder">
            {lost && <div>This chat was deleted or is gone</div>}
            <div>Pick a chat or start a new one</div>
          </div>
        )}
      </div>
    </div>
  );
}
