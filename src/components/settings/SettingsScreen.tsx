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
import {
  SECTION_IDS,
  type SectionId,
  searchSettings,
} from "../../settingsSearch";
import { formatVersion } from "../../updater";
import type { useUpdater } from "../../useUpdater";
import AboutSection from "./AboutSection";
import AgentSection from "./AgentSection";
import BoardSection from "./BoardSection";
import JiraSection from "./JiraSection";
import ReposSection from "./ReposSection";
import type { SectionProps } from "./ui";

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
  repos: {
    title: "Repositories",
    desc: "Folders where jirmux looks for git repositories.",
    glyph: "R",
    color: "#22a06b",
  },
  agent: {
    title: "Agent",
    desc: "Environment passed to Claude Code sessions.",
    glyph: "A",
    color: "#a855f7",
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

const PANES: Record<
  Exclude<SectionId, "about">,
  ComponentType<SectionProps>
> = {
  jira: JiraSection,
  repos: ReposSection,
  agent: AgentSection,
  board: BoardSection,
};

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
}: {
  /** `changed`: a save touched something the board depends on. */
  onClose: (changed: boolean) => void;
  updater: Updater;
}) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [loadError, setLoadError] = useState<ApiError | null>(null);
  const [query, setQuery] = useState("");
  const [section, setSection] = useState<SectionId>("jira");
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
      (s) => alive && setSettings(s),
      (e) => alive && setLoadError(toApiError(e)),
    );
    return () => {
      alive = false;
    };
  }, []);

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

  let pane: ReactNode;
  if (section === "about") {
    pane = <AboutSection updater={updater} highlight={result.rows} />;
  } else if (loadError) {
    pane = <div className="err-text">{loadError.message}</div>;
  } else if (!settings) {
    pane = <div className="st-desc">Loading…</div>;
  } else {
    const Pane = PANES[section];
    pane = (
      <Pane
        settings={settings}
        onChanged={(patch) => {
          if (BOARD_FIELDS.some((f) => f in patch)) boardChanged.current = true;
          setSettings((s) => s && { ...s, ...patch });
        }}
        highlight={result.rows}
      />
    );
  }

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
      </main>
    </div>
  );
}
