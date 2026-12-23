import {
  type ComponentType,
  type ReactNode,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { getSettings } from "../../api";
import type { Settings } from "../../bindings/Settings";
import { type ApiError, toApiError } from "../../errors";
import { type JiraStore, JiraStoreContext } from "../../jiraStore";
import {
  SECTION_IDS,
  type SectionId,
  searchSettings,
} from "../../settingsSearch";
import { formatVersion } from "../../updater";
import type { useUpdater } from "../../useUpdater";
import AboutSection from "./AboutSection";
import AgentSection from "./AgentSection";
import AgentsSection from "./AgentsSection";
import BitbucketSection from "./BitbucketSection";
import BoardSection from "./BoardSection";
import JiraSection from "./JiraSection";
import PipelineSection from "./PipelineSection";
import ReposSection from "./ReposSection";
import type { PaneProps } from "./ui";

type Updater = ReturnType<typeof useUpdater>;

const META: Record<
  SectionId,
  { title: string; desc: string; glyph: string; color: string }
> = {
  jira: {
    title: "Jira",
    desc: "Server address and access token.",
    glyph: "J",
    color: "#3b82f6",
  },
  bitbucket: {
    title: "Bitbucket",
    desc: "Server address and access token for pull requests.",
    glyph: "P",
    color: "#0ea5e9",
  },
  repos: {
    title: "Repositories",
    desc: "Folders where jirmux looks for git repositories.",
    glyph: "R",
    color: "#22a06b",
  },
  agent: {
    title: "Claude Code",
    desc: "Environment passed to Claude Code in chats and the task analysis.",
    glyph: "C",
    color: "#a855f7",
  },
  agents: {
    title: "Agents",
    desc: "Roles the pipeline uses: what each is told and what it may do.",
    glyph: "A",
    color: "#ec4899",
  },
  pipeline: {
    title: "Pipeline",
    desc: "What happens to a task after its analysis.",
    glyph: "⇉",
    color: "#6366f1",
  },
  board: {
    title: "Board",
    desc: "How the board columns are ordered.",
    glyph: "B",
    color: "#f59e0b",
  },
  about: {
    title: "About",
    desc: "Version and updates.",
    glyph: "i",
    color: "#6b7280",
  },
};

const PANES: Record<Exclude<SectionId, "about">, ComponentType<PaneProps>> = {
  jira: JiraSection,
  bitbucket: BitbucketSection,
  repos: ReposSection,
  agent: AgentSection,
  agents: AgentsSection,
  pipeline: PipelineSection,
  board: BoardSection,
};

const PANE_IDS = Object.keys(PANES) as (keyof typeof PANES)[];

/** Sidebar sections above the spacer; About sits alone at the bottom. */
const MAIN = SECTION_IDS.filter((id) => id !== "about");

/** Fields whose change makes the board worth reloading. */
const BOARD_FIELDS: (keyof Settings)[] = [
  "jira_url",
  "jira_insecure_tls",
  "has_token",
  "status_order",
];

export default function SettingsScreen({
  onClose,
  updater,
  jira,
  start,
}: {
  /** `changed`: a save touched something the board depends on. */
  onClose: (changed: boolean) => void;
  updater: Updater;
  /**
   * Jira apply queue owned by the caller, so that a check outlives this
   * screen: a reopened screen shows it, and the caller learns how it ended.
   */
  jira: JiraStore;
  /** The section to open first. */
  start: SectionId;
}) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [loadError, setLoadError] = useState<ApiError | null>(null);
  const [query, setQuery] = useState("");
  const [section, setSection] = useState<SectionId>(start);
  const searchRef = useRef<HTMLInputElement>(null);
  const mainRef = useRef<HTMLElement>(null);
  // Set once a save touches a field in BOARD_FIELDS.
  const boardChanged = useRef(false);
  const close = () => onClose(boardChanged.current);
  const closeRef = useRef(close);
  closeRef.current = close;
  const queryRef = useRef(query);
  queryRef.current = query;

  useEffect(() => {
    let alive = true;
    getSettings().then(
      // A check that finished while this was loading may not be in `s`.
      (s) => alive && setSettings({ ...s, ...jira.persisted() }),
      (e) => alive && setLoadError(toApiError(e)),
    );
    return () => {
      alive = false;
    };
  }, [jira]);

  const onChanged = (patch: Partial<Settings>) => {
    if (BOARD_FIELDS.some((f) => f in patch)) boardChanged.current = true;
    setSettings((s) => s && { ...s, ...patch });
  };
  const onChangedRef = useRef(onChanged);
  onChangedRef.current = onChanged;
  // Jira saves arrive from the store, whichever pane (if any) started them.
  useEffect(() => jira.onPersisted((p) => onChangedRef.current(p)), [jira]);

  const result = useMemo(() => searchSettings(query), [query]);

  useEffect(() => {
    if (!result.sections.has(section)) {
      const first = SECTION_IDS.find((id) => result.sections.has(id));
      if (first) setSection(first);
    }
  }, [result, section]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
        return;
      }
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const el = document.activeElement as HTMLElement | null;
      if (el === searchRef.current && queryRef.current) {
        setQuery("");
        return;
      }
      // Focus inside the pane (a field, toggle, button or board row) is
      // dropped first; only Esc with nothing focused there leaves the screen.
      if (el && el !== mainRef.current && mainRef.current?.contains(el)) {
        el.blur();
        return;
      }
      closeRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const current = META[section];
  const noResults = result.sections.size === 0;

  let pane: ReactNode = null;
  if (section === "about") {
    pane = <AboutSection updater={updater} highlight={result.rows} />;
  } else if (loadError) {
    pane = <div className="err-text">{loadError.message}</div>;
  } else if (!settings) {
    pane = <div className="st-desc">Loading…</div>;
  }
  // Once loaded, every section stays mounted and only the current one is
  // shown: switching sections, a search jump or "No results" keep each
  // section's draft and save queue.
  const panes =
    settings &&
    PANE_IDS.map((id) => {
      const Pane = PANES[id];
      const active = !noResults && id === section;
      return (
        <div key={id} hidden={!active}>
          <Pane
            settings={settings}
            onChanged={onChanged}
            highlight={result.rows}
            active={active}
          />
        </div>
      );
    });

  const item = (id: SectionId) => {
    const s = META[id];
    const enabled = result.sections.has(id);
    return (
      <button
        type="button"
        key={id}
        className={`st-item${id === section ? " act" : ""}`}
        aria-disabled={!enabled}
        aria-current={id === section ? "page" : undefined}
        onClick={() => enabled && setSection(id)}
      >
        <span
          className="st-glyph"
          aria-hidden="true"
          style={{ background: s.color }}
        >
          {s.glyph}
        </span>
        <span>{s.title}</span>
        {id === "about" && updater.version && (
          <span className="st-ver">{formatVersion(updater.version)}</span>
        )}
      </button>
    );
  };

  return (
    <div className="st-root">
      <nav className="st-side">
        <button type="button" className="st-back" onClick={close}>
          ‹ Back to board
        </button>
        <input
          ref={searchRef}
          type="search"
          className="st-search"
          placeholder="Search"
          aria-label="Search settings"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        {MAIN.map(item)}
        <div className="st-spacer" />
        {item("about")}
      </nav>
      <main className="st-main" ref={mainRef}>
        {noResults ? (
          <div className="st-empty">No results</div>
        ) : (
          <>
            <h2 className="st-title">{current.title}</h2>
            <p className="st-desc">{current.desc}</p>
            {pane}
          </>
        )}
        <JiraStoreContext.Provider value={jira}>
          {panes}
        </JiraStoreContext.Provider>
      </main>
    </div>
  );
}
