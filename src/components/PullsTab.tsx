import { type ReactNode, useCallback, useEffect, useState } from "react";
import {
  createPullRequest,
  draftPullRequest,
  fetchTaskRepos,
  getPulls,
  type Issue,
  loadPullRequests,
  openUrl,
  pushBranch,
  type RepoPulls,
  type Step,
  type TaskBranch,
} from "../api";
import { showBranchInDiff } from "../diffPlace";
import { type ApiError, toApiError } from "../errors";
import { plural } from "../plural";
import { isSpare, readTargets, writeTarget } from "../pulls";
import { relativeTime } from "../time";
import { useKept } from "../useKept";
import { usePoll } from "../usePoll";
import { useVisible } from "../useVisible";
import { useWork } from "../useWork";
import ErrorBanner from "./ErrorBanner";
import ErrorDot from "./ErrorDot";
import PullForm, { type PullDraft } from "./PullForm";

const POLL_MS = 5_000;

interface Props {
  issue: Issue;
  onOpenDiff: () => void;
  onConnectBitbucket: () => void;
}

interface TabContext extends Props {
  refresh: () => void;
  /** Bitbucket is being asked: what it knows may still change. */
  loading: boolean;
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
  const loading = useWork(`pulls-load/${key}`, refresh);
  const [unasked, setUnasked] = useKept<Record<string, ApiError>>(
    `pulls-unasked/${key}`,
    {},
  );
  const reload = () =>
    void loading.run(async () => setUnasked(await loadPullRequests(key)));
  // biome-ignore lint/correctness/useExhaustiveDependencies: once, when the tab opens; the task does not change while it is open.
  useEffect(() => {
    if (!loading.busy) reload();
  }, []);
  const fetching = useWork(`pulls-fetch/${key}`, reload);
  const [failed, setFailed] = useKept<Record<string, ApiError>>(
    `pulls-failed/${key}`,
    {},
  );
  const fetchAll = () => {
    setFailed({});
    return fetching.run(async () => setFailed(await fetchTaskRepos(key)));
  };
  const busy = fetching.busy || loading.busy;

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
  const tab = { ...props, refresh, loading: loading.busy };
  const connected = !repos.some(
    (r) => r.error === null && r.hosting === "not_connected",
  );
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
          disabled={busy}
          title="git fetch in the repositories of the task, then their pull requests from Bitbucket"
          onClick={() => void fetchAll()}
        >
          {busy ? "Refreshing…" : "Refresh"}
        </button>
      </div>
      {fetching.error && (
        <ErrorBanner {...fetching.error} onDismiss={fetching.dismiss} />
      )}
      {loading.error && (
        <ErrorBanner {...loading.error} onDismiss={loading.dismiss} />
      )}
      {!connected && (
        <div className="pulls-line">
          <span className="muted">
            Connect Bitbucket to see and create pull requests
          </span>
          <button type="button" onClick={props.onConnectBitbucket}>
            Connect…
          </button>
        </div>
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
          {unasked[r.path] && <ErrorBanner {...unasked[r.path]} />}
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
      <header>
        {repo.name}
        {repo.origin && repo.hosting === "elsewhere" && (
          <small className="muted">not on the connected Bitbucket</small>
        )}
      </header>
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
  const formKey = `${branch.id}\n${s.from}\n${s.to}`;
  const [draft, setDraft] = useKept<PullDraft | null>(
    `pull-draft/${formKey}`,
    null,
  );
  const drafting = useWork(`pull-drafting/${formKey}`, () => {});
  const creating = useWork(`pull-creating/${formKey}`, tab.refresh);
  const open = () =>
    drafting.run(async () => {
      const suggested = await draftPullRequest(tab.issue, repo.path, s);
      setDraft({ ...suggested, without: [] });
    });
  const create = (d: PullDraft) =>
    creating.run(async () => {
      const names = d.reviewers.map((r) => r.name);
      await createPullRequest(
        tab.issue.key,
        repo.path,
        s,
        d.title.trim(),
        d.description.trim(),
        names.filter((n) => !d.without.includes(n)),
      );
      setDraft(null);
    });
  const [linkError, setLinkError] = useState<string | null>(null);

  const settled = s.state === "done" || s.state === "open";
  // The text of a pull request that is there now is not for the next one.
  const over = settled && draft !== null && !creating.busy;
  useEffect(() => {
    if (over) setDraft(null);
  }, [over, setDraft]);
  const canCreate = s.state === "ready";
  const form = canCreate && repo.hosting === "ready" ? draft : null;
  const why =
    s.state === "unpushed"
      ? "Push the branch first"
      : s.state === "waiting"
        ? branch.steps[0].state === "done"
          ? `How far the merge into ${s.from} got is not known here: try Refresh`
          : `No merge of the branch into ${s.from} was found`
        : undefined;
  const url = s.pr?.url;
  return (
    <>
      <div className={`pulls-line pulls-step ${s.state}`}>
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
        {repo.hosting === "ready" &&
          !settled &&
          s.state !== "nothing" &&
          !form && (
            <button
              type="button"
              disabled={!canCreate || drafting.busy || tab.loading}
              title={why}
              onClick={() => void open()}
            >
              {drafting.busy ? "Preparing…" : "Create pull request"}
            </button>
          )}
      </div>
      {form && (
        <PullForm
          draft={form}
          busy={creating.busy}
          waiting={tab.loading}
          onChange={setDraft}
          onCancel={() => {
            creating.dismiss();
            setDraft(null);
          }}
          onCreate={() => void create(form)}
        />
      )}
      {drafting.error && (
        <ErrorBanner {...drafting.error} onDismiss={drafting.dismiss} />
      )}
      {creating.error && (
        <ErrorBanner {...creating.error} onDismiss={creating.dismiss} />
      )}
      {linkError && (
        <ErrorBanner message={linkError} onDismiss={() => setLinkError(null)} />
      )}
    </>
  );
}
