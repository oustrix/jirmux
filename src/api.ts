import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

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

export interface Settings {
  jira_url: string;
  repo_roots: string[];
  has_token: boolean;
}

export const getBoard = () => invoke<Board>("get_board");

export const getTaskSessions = (key: string) =>
  invoke<RepoSessions[]>("get_task_sessions", { key });

export const refreshSessions = () => invoke<void>("refresh_sessions");

export const listRepos = () => invoke<Repo[]>("list_repos");

export const planWorktree = (key: string, repoPath: string) =>
  invoke<WorktreePlan>("plan_worktree", { key, repoPath });

export const createWorktreeAndStart = (
  key: string,
  summary: string,
  repoPath: string,
  base: string | undefined,
  expectedKind: WorktreePlan["kind"],
) =>
  invoke<string>("create_worktree_and_start", {
    key,
    summary,
    repoPath,
    base: base ?? null,
    expectedKind,
  });

export const PLAN_CHANGED = "План изменился, подтвердите ещё раз";

export const startSession = (key: string, summary: string, repo: string) =>
  invoke<void>("start_session", { key, summary, repo });

export const resumeSession = (sessionId: string) =>
  invoke<void>("resume_session", { sessionId });

export const openInJira = (key: string) => invoke<void>("open_in_jira", { key });

export const getSettings = () => invoke<Settings>("get_settings");

export const saveSettings = (
  jiraUrl: string,
  repoRoots: string[],
  token?: string,
) =>
  invoke<void>("save_settings", {
    jiraUrl,
    repoRoots,
    token: token ?? null,
  });

export const onSessionsChanged = (cb: () => void): Promise<UnlistenFn> =>
  listen("sessions-changed", () => cb());
