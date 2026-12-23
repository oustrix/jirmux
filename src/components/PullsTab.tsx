import { type ReactNode, useCallback, useState } from "react";
import {
  fetchTaskRepos,
  getPulls,
  type Issue,
  openUrl,
  pushBranch,
  type RepoPulls,
  type Step,
  type TaskBranch,
} from "../api";
import { showBranchInDiff } from "../diffPlace";
import { type ApiError, toApiError } from "../errors";
import { plural } from "../plural";
import {
  branchKey,
  canPush,
  isSpare,
  pullRequestMessage,
  readTargets,
  writeTarget,
} from "../pulls";
import { relativeTime } from "../time";
import { useKept } from "../useKept";
import { usePoll } from "../usePoll";
import { usePopup } from "../usePopup";
import { useSendToChat } from "../useSendToChat";
import { useVisible } from "../useVisible";
import { ChatPicker, SendTrouble } from "./ChatPicker";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";

const POLL_MS = 5_000;

interface Props {
  issue: Issue;
  onOpenChat: (id: string) => void;
  onOpenDiff: () => void;
}

interface TabContext extends Props {
  refresh: () => void;
}

/** What talks to `origin` goes on when the user leaves the tab. */
interface Work {
  busy: boolean;
  error: ApiError | null;
}
const IDLE: Work = { busy: false, error: null };

/** How far every branch of the task has got, in every repository. */
export default function PullsTab(props: Props) {
  const key = props.issue.key;
  const poll = usePoll(
    useCallback(() => getPulls(key, readTargets(key)), [key]),
    POLL_MS,
    { active: useVisible() },
  );
  const { data: repos, error, refresh } = poll;
  const [fetching, setFetching] = useKept<Work>(`pulls-fetch/${key}`, IDLE);
  const [failed, setFailed] = useKept<Record<string, ApiError>>(
    `pulls-failed/${key}`,
    {},
  );
  const fetchAll = async () => {
    setFetching({ busy: true, error: null });
    setFailed({});
    try {
      setFailed(await fetchTaskRepos(key));
      setFetching(IDLE);
    } catch (e) {
      setFetching({ busy: false, error: toApiError(e) });
    }
    refresh();
  };

  if (!repos)
    return error ? (
      <ErrorBanner message={error.message} />
    ) : (
      <div className="review-note">Loading…</div>
    );
  if (repos.length === 0)
    return (
      <div className="review-note">
        No repositories yet: add one in the Chats tab
      </div>
    );
  // The oldest one, or none when some repository was never fetched.
  const oldest = repos.map((r) => r.fetched ?? "").sort()[0];
  const tab = { ...props, refresh };
  return (
    <div className="pulls">
      <div className="pulls-line">
        <span className="muted">
          {oldest
            ? `As of the last fetch, ${relativeTime(oldest)}`
            : "Not fetched yet"}
        </span>
        <span className="review-space" />
        {error && <ErrorDot message={error.message} />}
        <button
          type="button"
          disabled={fetching.busy}
          title="git fetch in the repositories of the task"
          onClick={() => void fetchAll()}
        >
          {fetching.busy ? "Refreshing…" : "Refresh"}
        </button>
      </div>
      {fetching.error && (
        <GitError error={fetching.error} onDismiss={() => setFetching(IDLE)} />
      )}
      {repos.map((r) => (
        <Repository key={r.path} tab={tab} repo={r}>
          {failed[r.path] && (
            <GitError
              error={failed[r.path]}
              onDismiss={() =>
                setFailed(({ [r.path]: _, ...others }) => others)
              }
            />
          )}
        </Repository>
      ))}
    </div>
  );
}

function Repository({
  tab,
  repo,
  children,
}: {
  tab: TabContext;
  repo: RepoPulls;
  children: ReactNode;
}) {
  const spare = repo.branches.filter(isSpare);
  const row = (b: TaskBranch) => (
    <Branch key={b.name} tab={tab} repo={repo} branch={b} />
  );
  return (
    <section className="pulls-repo" aria-label={repo.name}>
      <header>{repo.name}</header>
      {children}
      {repo.branches.filter((b) => !isSpare(b)).map(row)}
      {repo.detached.map((dir) => (
        <div className="pulls-branch muted" key={dir}>
          {dir} is not on a branch
        </div>
      ))}
      {spare.length > 0 && (
        <details>
          <summary>
            {plural(spare.length, "more local branch", "more local branches")}
          </summary>
          {spare.map(row)}
        </details>
      )}
    </section>
  );
}

function Branch({
  tab,
  repo,
  branch: b,
}: {
  tab: TabContext;
  repo: RepoPulls;
  branch: TaskBranch;
}) {
  const id = branchKey(repo.path, b.name);
  const [{ busy, error }, setPush] = useKept<Work>(`push/${id}`, IDLE);
  const [typed, setTyped] = useKept<string | null>(`push-name/${id}`, null);
  const remote = (b.renamable && typed !== null ? typed : b.remote).trim();
  const pushable = canPush(b);

  const push = async () => {
    setPush({ busy: true, error: null });
    try {
      await pushBranch(tab.issue.key, repo.path, b, remote);
      setPush(IDLE);
      setTyped(null);
    } catch (e) {
      setPush({ busy: false, error: toApiError(e) });
    }
    tab.refresh();
  };

  const { worktree } = b;
  return (
    <div className="pulls-branch">
      <div className="pulls-line">
        <b className="pulls-name">{b.name}</b>
        {b.base ? (
          <span className="muted">a base branch: not pushed from here</span>
        ) : b.steps.length === 0 ? (
          <span className="muted">no origin to push to</span>
        ) : (
          <>
            <span className="muted">→ origin/{!b.renamable && b.remote}</span>
            {b.renamable && (
              <input
                aria-label={`Name of ${b.name} on origin`}
                value={typed ?? b.remote}
                disabled={busy}
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                onChange={(e) => setTyped(e.target.value)}
              />
            )}
            <PushState branch={b} pushable={pushable} />
          </>
        )}
        {b.uncommitted > 0 && (
          <span className="pulls-warn">
            {plural(b.uncommitted, "uncommitted file")}
          </span>
        )}
        <span className="review-space" />
        {worktree && (
          <button
            type="button"
            onClick={() => {
              showBranchInDiff(tab.issue.key, worktree);
              tab.onOpenDiff();
            }}
          >
            Show diff
          </button>
        )}
        {(pushable || busy) && (
          <button
            type="button"
            className="primary"
            disabled={busy || remote === ""}
            onClick={() => void push()}
          >
            {busy ? "Pushing…" : "Push"}
          </button>
        )}
      </div>
      {error && <GitError error={error} onDismiss={() => setPush(IDLE)} />}
      {b.steps.map((s, i) => (
        <PullStep
          key={`${s.from} ${s.to}`}
          tab={tab}
          repo={repo}
          branch={b}
          step={s}
          first={i === 0}
        />
      ))}
    </div>
  );
}

function PushState({
  branch: b,
  pushable,
}: {
  branch: TaskBranch;
  pushable: boolean;
}) {
  return (
    <>
      {b.to_push > 0 ? (
        <span>
          <b>{b.to_push}</b> to push
        </span>
      ) : pushable ? (
        <span>not on origin yet</span>
      ) : (
        b.published && (
          <span className="muted">
            <span className="pulls-ok">✓</span> pushed
          </span>
        )
      )}
      {b.behind > 0 && (
        <span className="pulls-warn">
          {plural(b.behind, "commit")} on origin not here
        </span>
      )}
    </>
  );
}

function PullStep({
  tab,
  repo,
  branch,
  step: s,
  first,
}: {
  tab: TabContext;
  repo: RepoPulls;
  branch: TaskBranch;
  step: Step;
  first: boolean;
}) {
  const id = branchKey(repo.path, branch.name);
  const [picking, setPicking] = useState(false);
  const { root, button } = usePopup(picking, () => setPicking(false));
  const to = useSendToChat({
    stateKey: `pull-ask/${id}\n${s.to}`,
    issue: tab.issue,
    message: () => pullRequestMessage(tab.issue.key, repo, branch, s),
    onOpen: tab.onOpenChat,
  });
  const [linkError, setLinkError] = useState<string | null>(null);

  const settled = s.state === "done" || s.state === "open";
  const canAsk = s.state === "ready" || s.state === "open";
  const why =
    s.state === "unpushed"
      ? "Push the branch first"
      : s.state === "waiting"
        ? `The branch is not in ${s.from} yet`
        : undefined;
  const url = s.pr?.url;
  return (
    <>
      <div className={`pulls-line pulls-step ${s.state}`} ref={root}>
        <span className="pulls-name">
          {first ? "branch" : s.from} →{" "}
          {first && !settled && branch.targets.length > 1 ? (
            <select
              aria-label={`Target of ${branch.name}`}
              value={s.to}
              onChange={(e) => {
                writeTarget(tab.issue.key, id, e.target.value);
                tab.refresh();
              }}
            >
              {branch.targets.map((t) => (
                <option key={t}>{t}</option>
              ))}
            </select>
          ) : (
            s.to
          )}
        </span>
        {!first && s.commits > 0 && (
          <span className="muted">
            {plural(s.commits, "commit")}, {s.own} of them from this branch
          </span>
        )}
        <span className="review-space" />
        {s.pr &&
          (url ? (
            <button
              type="button"
              className="link"
              onClick={() =>
                openUrl(url).catch((e) => setLinkError(toApiError(e).message))
              }
            >
              #{s.pr.id} ↗
            </button>
          ) : (
            <span>#{s.pr.id}</span>
          ))}
        {s.state === "done" && <span className="pulls-ok">✓ in {s.to}</span>}
        {s.state === "nothing" && <span className="muted">no new commits</span>}
        {s.state !== "done" && s.state !== "nothing" && (
          <button
            type="button"
            className={s.state === "open" ? "link" : undefined}
            ref={button}
            aria-expanded={picking}
            disabled={!canAsk || to.sending}
            title={why}
            onClick={() => {
              if (!picking) to.reset();
              setPicking(!picking);
            }}
          >
            {to.sending
              ? "Asking…"
              : s.state === "open"
                ? "Ask again ▾"
                : "Ask for a pull request ▾"}
          </button>
        )}
        {picking && canAsk && (
          <ChatPicker
            taskKey={tab.issue.key}
            onPick={(chat) => {
              setPicking(false);
              void to.send(chat);
            }}
            onError={to.setError}
          />
        )}
      </div>
      {linkError && (
        <ErrorBanner message={linkError} onDismiss={() => setLinkError(null)} />
      )}
      <SendTrouble to={to} blocked={!canAsk} />
    </>
  );
}

/** What went wrong in words, and git's own lines. */
function GitError({
  error,
  onDismiss,
}: {
  error: ApiError;
  onDismiss: () => void;
}) {
  return (
    <div className="pulls-error" role="alert">
      <div>
        {error.message}
        {error.detail && <pre>{error.detail}</pre>}
      </div>
      <button type="button" onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}
