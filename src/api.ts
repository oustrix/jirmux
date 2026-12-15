import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { toApiError } from "./errors";

export interface Sprint {
  id: number;
  name: string;
  state: string;
  start_date: string | null;
}

export interface Issue {
  key: string;
  summary: string;
  status: string;
  status_category: string;
  issue_type: string;
  priority: string | null;
  sprints: Sprint[];
}

export interface Board {
  sprint: Sprint | null;
  issues: Issue[];
}

export interface SessionMeta {
  id: string;
  cwd: string;
  title: string | null;
  preview: string | null;
  last_activity: string | null;
  user_messages: number;
}

export interface RepoSessions {
  repo: string;
  path: string;
  sessions: SessionMeta[];
}

export interface Repo {
  name: string;
  path: string;
}

export type WorktreePlan =
  | { kind: "Reuse"; path: string }
  | { kind: "AddExistingBranch"; path: string; branch: string }
  | {
      kind: "AddNewBranch";
      path: string;
      branch: string;
      base: string | null;
      local_branches: string[];
    }
  | { kind: "Conflict"; reason: string };

export interface SessionSummary {
  count: number;
  latest: string | null;
}

export interface Settings {
  jira_url: string;
  repo_roots: string[];
  has_token: boolean;
  jira_insecure_tls: boolean;
}

/** Every command rejects with a normalized `{code, message}` (see errors.ts). */
function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(cmd, args).catch((e) => {
    throw toApiError(e);
  });
}

export const getBoard = () => call<Board>("get_board");

export const getTaskSessions = (key: string) =>
  call<RepoSessions[]>("get_task_sessions", { key });

export const getSessionSummaries = (keys: string[]) =>
  call<Record<string, SessionSummary>>("get_session_summaries", { keys });

export const refreshSessions = () => call<void>("refresh_sessions");

export const listRepos = () => call<Repo[]>("list_repos");

export const planWorktree = (key: string, repoPath: string) =>
  call<WorktreePlan>("plan_worktree", { key, repoPath });

export const createWorktreeAndStart = (
  key: string,
  summary: string,
  repoPath: string,
  base: string | undefined,
  expectedPlan: WorktreePlan,
) =>
  call<string>("create_worktree_and_start", {
    key,
    summary,
    repoPath,
    base: base ?? null,
    expectedPlan,
  });

export const startSession = (key: string, summary: string, repo: string) =>
  call<void>("start_session", { key, summary, repo });

export const resumeSession = (sessionId: string) =>
  call<void>("resume_session", { sessionId });

export const openInJira = (key: string) => call<void>("open_in_jira", { key });

export const getSettings = () => call<Settings>("get_settings");

export const saveSettings = (
  jiraUrl: string,
  repoRoots: string[],
  token: string | undefined,
  jiraInsecureTls: boolean,
) =>
  call<void>("save_settings", {
    jiraUrl,
    repoRoots,
    token: token ?? null,
    jiraInsecureTls,
  });

export const onSessionsChanged = (cb: () => void): Promise<UnlistenFn> =>
  listen("sessions-changed", () => cb());
