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

function useWork(key: string, onEnd: () => void) {
  const [work, setWork] = useKept<Work>(key, IDLE);
  const run = async (job: () => Promise<void>) => {
    setWork({ busy: true, error: null });
    try {
      await job();
      setWork(IDLE);
    } catch (e) {
      setWork({ busy: false, error: toApiError(e) });
    }
    onEnd();
  };
  return { ...work, run, dismiss: () => setWork(IDLE) };
}

/** How far every branch of the task has got, in every repository. */
export default function PullsTab(props: Props) {
  const key = props.issue.key;
  const poll = usePoll(
    useCallback(() => getPulls(key, readTargets(key)), [key]),
    POLL_MS,
    { active: useVisible() },
  );
  const { data: repos, error, refresh } = poll;
  const fetching = useWork(`pulls-fetch/${key}`, refresh);
  const [failed, setFailed] = useKept<Record<string, ApiError>>(
    `pulls-failed/${key}`,
    {},
  );
  const fetchAll = () => {
    setFailed({});
    return fetching.run(async () => setFailed(await fetchTaskRepos(key)));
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
            : "When origin was last fetched is not known"}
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
        <ErrorBanner {...fetching.error} onDismiss={fetching.dismiss} />
      )}
      {repos.map((r) => (
        <Repository key={r.path} tab={tab} repo={r}>
          {failed[r.path] && (
            <ErrorBanner
              {...failed[r.path]}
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
      {repo.error !== null && <ErrorBanner message={repo.error} />}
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
  const pushing = useWork(`push/${b.id}`, tab.refresh);
  const { busy } = pushing;
  const [typed, setTyped] = useKept<string | null>(`push-name/${b.id}`, null);
  const remote = (b.renamable && typed !== null ? typed : b.remote).trim();

  const push = () =>
    pushing.run(async () => {
      // What was typed stays: until the list is read again the row still offers
      // the push, and it must not go to another name.
      await pushBranch(tab.issue.key, repo.path, b, remote);
    });

  const { worktree } = b;
  return (
    <div className="pulls-branch">
      <div className="pulls-line">
        <b className="pulls-name">{b.name}</b>
        {b.push === "base" ? (
          <span className="muted">a base branch: not pushed from here</span>
        ) : b.push === "no_origin" ? (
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
            <PushState branch={b} />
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
        {(b.push === "ready" || busy) && (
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
      {pushing.error && (
        <ErrorBanner {...pushing.error} onDismiss={pushing.dismiss} />
      )}
      {b.steps.map((s) => (
        <PullStep
          key={`${s.from} ${s.to}`}
          tab={tab}
          repo={repo}
          branch={b}
          step={s}
        />
      ))}
    </div>
  );
}

function PushState({ branch: b }: { branch: TaskBranch }) {
  return (
    <>
      {b.to_push > 0 ? (
        <span>
          <b>{b.to_push}</b> to push
        </span>
      ) : b.push === "ready" ? (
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
}: {
  tab: TabContext;
  repo: RepoPulls;
  branch: TaskBranch;
  step: Step;
}) {
  const [picking, setPicking] = useState(false);
  const { root, button } = usePopup(picking, () => setPicking(false));
  const to = useSendToChat({
    stateKey: `pull-ask/${branch.id}\n${s.to}`,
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
        ? `No merge of the branch into ${s.from} was found`
        : undefined;
  const url = s.pr?.url;
  return (
    <>
      <div className={`pulls-line pulls-step ${s.state}`} ref={root}>
        <span className="pulls-name">
          {s.promotion ? s.from : "branch"} →{" "}
          {!s.promotion && !settled && branch.targets.length > 1 ? (
            <select
              aria-label={`Target of ${branch.name}`}
              value={s.to}
              onChange={(e) => {
                writeTarget(tab.issue.key, branch.id, e.target.value);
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
        {s.brings && s.brings.commits > 0 && (
          <span className="muted">
            {plural(s.brings.commits, "commit")}, {s.brings.own} of them from
            this branch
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
