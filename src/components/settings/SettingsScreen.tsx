import { useEffect, useMemo, useRef, useState } from "react";
import { getSettings } from "../../api";
import type { Settings } from "../../bindings/Settings";
import { type ApiError, toApiError } from "../../errors";
import { type SectionId, searchSettings } from "../../settingsSearch";
import { formatVersion } from "../../updater";
import type { useUpdater } from "../../useUpdater";
import AboutSection from "./AboutSection";
import AgentSection from "./AgentSection";
import BoardSection from "./BoardSection";
import JiraSection from "./JiraSection";
import ReposSection from "./ReposSection";

type Updater = ReturnType<typeof useUpdater>;

const SECTIONS: {
  id: SectionId;
  title: string;
  desc: string;
  glyph: string;
  color: string;
}[] = [
  {
    id: "jira",
    title: "Jira",
    desc: "Server address and access token.",
    glyph: "J",
    color: "#3b82f6",
  },
  {
    id: "repos",
    title: "Repositories",
    desc: "Folders where jirmux looks for git repositories.",
    glyph: "R",
    color: "#22a06b",
  },
  {
    id: "agent",
    title: "Agent",
    desc: "Environment passed to Claude Code sessions.",
    glyph: "A",
    color: "#a855f7",
  },
  {
    id: "board",
    title: "Board",
    desc: "How the board columns are ordered.",
    glyph: "B",
    color: "#f59e0b",
  },
  {
    id: "about",
    title: "About",
    desc: "Version and updates.",
    glyph: "i",
    color: "#6b7280",
  },
];

const ORDER = SECTIONS.map((s) => s.id);

export default function SettingsScreen({
  onClose,
  updater,
}: {
  onClose: () => void;
  updater: Updater;
}) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [loadError, setLoadError] = useState<ApiError | null>(null);
  const [query, setQuery] = useState("");
  const [section, setSection] = useState<SectionId>("jira");
  const searchRef = useRef<HTMLInputElement>(null);
  const mainRef = useRef<HTMLElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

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
      const first = ORDER.find((id) => result.sections.has(id));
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
      if (el === searchRef.current) {
        if (query) {
          setQuery("");
          return;
        }
        closeRef.current();
        return;
      }
      // Focus inside the pane (a field, toggle, button or board row) is
      // dropped first; only Esc with nothing focused there leaves the screen.
      if (
        el &&
        (el.tagName === "INPUT" ||
          el.tagName === "TEXTAREA" ||
          el.tagName === "SELECT" ||
          (el !== mainRef.current && mainRef.current?.contains(el)))
      ) {
        el.blur();
        return;
      }
      closeRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [query]);

  const current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0];
  const noResults = result.sections.size === 0;
  const props = settings && {
    settings,
    onChanged: (patch: Partial<Settings>) =>
      setSettings((s) => s && { ...s, ...patch }),
    highlight: result.rows,
  };

  const item = (s: (typeof SECTIONS)[number]) => {
    const enabled = result.sections.has(s.id);
    return (
      <button
        type="button"
        key={s.id}
        className={`st-item${s.id === section ? " act" : ""}`}
        aria-disabled={!enabled}
        aria-current={s.id === section ? "page" : undefined}
        onClick={() => enabled && setSection(s.id)}
      >
        <span
          className="st-glyph"
          aria-hidden="true"
          style={{ background: s.color }}
        >
          {s.glyph}
        </span>
        <span>{s.title}</span>
        {s.id === "about" && updater.version && (
          <span className="st-ver">{formatVersion(updater.version)}</span>
        )}
      </button>
    );
  };

  return (
    <div className="st-root">
      <nav className="st-side">
        <button type="button" className="st-back" onClick={onClose}>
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
        {SECTIONS.filter((s) => s.id !== "about").map(item)}
        <div className="st-spacer" />
        {item(SECTIONS[SECTIONS.length - 1])}
      </nav>
      <main className="st-main" ref={mainRef}>
        {noResults ? (
          <div className="st-empty">No results</div>
        ) : (
          <>
            <h2 className="st-title">{current.title}</h2>
            <p className="st-desc">{current.desc}</p>
            {section === "about" ? (
              <AboutSection updater={updater} highlight={result.rows} />
            ) : loadError ? (
              <div className="err-text">{loadError.message}</div>
            ) : !props ? (
              <div className="st-desc">Loading…</div>
            ) : section === "jira" ? (
              <JiraSection {...props} />
            ) : section === "repos" ? (
              <ReposSection {...props} />
            ) : section === "agent" ? (
              <AgentSection {...props} />
            ) : (
              <BoardSection {...props} />
            )}
          </>
        )}
      </main>
    </div>
  );
}
