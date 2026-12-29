/** Settings sections in sidebar order. */
export const SECTION_IDS = [
  "jira",
  "bitbucket",
  "repos",
  "agent",
  "agents",
  "pipeline",
  "board",
  "about",
] as const;
export type SectionId = (typeof SECTION_IDS)[number];

interface SearchEntry {
  /** Row id, also used as `data-row` in the section markup. */
  id: string;
  section: SectionId;
  title: string;
  keywords: string[];
}

const SETTINGS_INDEX: SearchEntry[] = [
  {
    id: "jira.url",
    section: "jira",
    title: "Server URL",
    keywords: ["url", "server", "host"],
  },
  {
    id: "jira.token",
    section: "jira",
    title: "Personal access token",
    keywords: ["token", "pat", "keychain", "password"],
  },
  {
    id: "jira.tls",
    section: "jira",
    title: "Skip TLS verification",
    keywords: ["tls", "ssl", "certificate", "https", "insecure"],
  },
  {
    id: "jira.status",
    section: "jira",
    title: "Connection",
    keywords: ["test", "connected"],
  },
  {
    id: "bitbucket.url",
    section: "bitbucket",
    title: "Server URL",
    keywords: ["url", "server", "host", "bitbucket"],
  },
  {
    id: "bitbucket.token",
    section: "bitbucket",
    title: "HTTP access token",
    keywords: ["token", "keychain", "password", "pull request"],
  },
  {
    id: "bitbucket.tls",
    section: "bitbucket",
    title: "Skip TLS verification",
    keywords: ["tls", "ssl", "certificate", "https", "insecure"],
  },
  {
    id: "bitbucket.status",
    section: "bitbucket",
    title: "Connection",
    keywords: ["connected", "disconnect"],
  },
  {
    id: "repos.root",
    section: "repos",
    title: "Repository folder",
    keywords: ["repo", "git", "folder", "root", "worktree"],
  },
  {
    id: "repos.index",
    section: "repos",
    title: "Code index",
    keywords: ["codebase", "memory", "mcp", "index", "graph", "analysis"],
  },
  {
    id: "agent.env",
    section: "agent",
    title: "Environment variables",
    keywords: ["env", "variable", "proxy", "claude"],
  },
  {
    id: "agents.list",
    section: "agents",
    title: "Agents",
    keywords: [
      "agent",
      "prompt",
      "skill",
      "model",
      "architect",
      "implementer",
      "mcp",
    ],
  },
  {
    id: "pipeline.auto",
    section: "pipeline",
    title: "Prepare solutions by itself",
    keywords: ["factory", "pipeline", "automatic", "start", "architect"],
  },
  {
    id: "pipeline.limits",
    section: "pipeline",
    title: "At the same time",
    keywords: [
      "factory",
      "pipeline",
      "limit",
      "tasks after approval",
      "architects",
      "reviews",
    ],
  },
  {
    id: "pipeline.review",
    section: "pipeline",
    title: "Review of the code",
    keywords: ["factory", "pipeline", "revmux", "review", "tokens", "limit"],
  },
  {
    id: "board.order",
    section: "board",
    title: "Column order",
    keywords: ["status", "column", "order", "sort"],
  },
  {
    id: "about.version",
    section: "about",
    title: "Version and updates",
    keywords: ["update", "version", "about"],
  },
];

/** Empty query matches every section and no particular rows. */
export function searchSettings(q: string): {
  sections: Set<SectionId>;
  rows: Set<string>;
} {
  const needle = q.trim().toLowerCase();
  if (!needle) return { sections: new Set(SECTION_IDS), rows: new Set() };
  const sections = new Set<SectionId>();
  const rows = new Set<string>();
  for (const e of SETTINGS_INDEX) {
    const hit =
      e.title.toLowerCase().includes(needle) ||
      e.keywords.some((k) => k.includes(needle));
    if (hit) {
      sections.add(e.section);
      rows.add(e.id);
    }
  }
  return { sections, rows };
}
