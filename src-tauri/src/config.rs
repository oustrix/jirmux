use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    pub jira_url: String,
    /// The one folder jirmux searches for git repositories. No default: until
    /// the user picks one, there are no repositories. Configs written before
    /// it existed carry `repo_roots = [...]`; `load_config` takes its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<PathBuf>,
    /// Do not verify Jira's TLS certificate (e.g. a corporate CA the system
    /// does not trust). Off unless the user turns it on in Settings.
    #[serde(default)]
    pub jira_insecure_tls: bool,
    /// Bitbucket Server / Data Center, for pull requests; empty: not used.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bitbucket_url: String,
    /// The same as `jira_insecure_tls`, for Bitbucket.
    #[serde(default)]
    pub bitbucket_insecure_tls: bool,
    /// Board column order inside one Jira status category: each entry is a
    /// case-insensitive status name or part of one, earlier entries go first.
    #[serde(default = "default_status_order")]
    pub status_order: Vec<String>,
    /// Environment variables exported into every `claude` launch.
    #[serde(default, deserialize_with = "scalar_strings")]
    pub agent_env: BTreeMap<String, String>,
    /// Automatic task analysis (`[analysis]`); a partial table keeps the
    /// defaults for the keys it omits.
    #[serde(default)]
    pub analysis: AnalysisConfig,
    /// The agent pipeline (`[pipeline]`), with defaults for omitted keys.
    #[serde(default)]
    pub pipeline: PipelineConfig,
    /// Holidays and vacations (`[[days_off]]`), on top of Saturdays and
    /// Sundays; dates are `YYYY-MM-DD`, `to` inclusive, sorted by `from`.
    #[serde(default, deserialize_with = "lenient_days_off")]
    pub days_off: Vec<DayOff>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct DayOff {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub label: String,
}

impl DayOff {
    /// A day off in canonical form (see `parse_day`), `from <= to`, the
    /// label trimmed; the error is the message shown to the user.
    pub fn new(from: &str, to: &str, label: &str) -> Result<Self, String> {
        let day = |s: &str| parse_day(s).ok_or_else(|| format!("Invalid date: {s}"));
        let (from, to) = (day(from)?, day(to)?);
        if from > to {
            return Err("\"From\" must not be after \"To\"".into());
        }
        Ok(DayOff {
            from: from.to_string(),
            to: to.to_string(),
            label: label.trim().into(),
        })
    }
}

/// The stored order of `Config::days_off`.
pub fn sort_days_off(days: &mut [DayOff]) {
    days.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
}

/// Limits and switches of the headless `claude -p` task analysis.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AnalysisConfig {
    #[serde(default = "d_true")]
    pub enabled: bool,
    /// Analyses running at once.
    #[serde(default = "d_concurrency")]
    pub concurrency: u32,
    #[serde(default = "d_select_model")]
    pub select_model: String,
    #[serde(default = "d_select_max_turns")]
    pub select_max_turns: u32,
    #[serde(default = "d_select_timeout_min")]
    pub select_timeout_min: u64,
    #[serde(default = "d_deep_max_turns")]
    pub deep_max_turns: u32,
    #[serde(default = "d_deep_timeout_min")]
    pub deep_timeout_min: u64,
    /// Wait after a task changed before it is analysed again.
    #[serde(default = "d_debounce_min")]
    pub debounce_min: u64,
    /// Name of the Jira MCP server in `~/.claude.json`.
    #[serde(default = "d_jira_mcp_server")]
    pub jira_mcp_server: String,
}

fn d_true() -> bool {
    true
}
fn d_concurrency() -> u32 {
    2
}
fn d_select_model() -> String {
    "sonnet".into()
}
fn d_select_max_turns() -> u32 {
    20
}
fn d_select_timeout_min() -> u64 {
    5
}
fn d_deep_max_turns() -> u32 {
    200
}
fn d_deep_timeout_min() -> u64 {
    45
}
fn d_debounce_min() -> u64 {
    10
}
fn d_jira_mcp_server() -> String {
    "atlassian".into()
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        AnalysisConfig {
            enabled: d_true(),
            concurrency: d_concurrency(),
            select_model: d_select_model(),
            select_max_turns: d_select_max_turns(),
            select_timeout_min: d_select_timeout_min(),
            deep_max_turns: d_deep_max_turns(),
            deep_timeout_min: d_deep_timeout_min(),
            debounce_min: d_debounce_min(),
            jira_mcp_server: d_jira_mcp_server(),
        }
    }
}

/// Switches and limits of the agent pipeline.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, rename = "PipelineSettings")]
pub struct PipelineConfig {
    /// A successful analysis starts the pipeline by itself.
    #[serde(default = "d_true")]
    pub auto: bool,
    /// Tasks at once past the approval.
    #[serde(default = "d_pipeline_limit")]
    pub tasks: u32,
    /// Architects and Analysts at once, before it.
    #[serde(default = "d_pipeline_limit")]
    pub architects: u32,
    /// Reviews of code at once: each has several reviewers.
    #[serde(default = "d_reviews")]
    pub reviews: u32,
    /// How many tokens the reviews of a task may use before the loop asks the user,
    /// in millions.
    #[serde(default = "d_review_tokens")]
    #[ts(type = "number")]
    pub review_tokens: u64,
}

fn d_review_tokens() -> u64 {
    15
}

impl PipelineConfig {
    pub fn tokens_for_reviews(&self) -> u64 {
        self.review_tokens.saturating_mul(1_000_000)
    }
}

fn d_reviews() -> u32 {
    1
}

fn d_pipeline_limit() -> u32 {
    2
}

impl Default for PipelineConfig {
    fn default() -> Self {
        PipelineConfig {
            auto: d_true(),
            tasks: d_pipeline_limit(),
            architects: d_pipeline_limit(),
            reviews: d_reviews(),
            review_tokens: d_review_tokens(),
        }
    }
}

/// In Progress before Review before Test, whatever the issues' rank.
pub fn default_status_order() -> Vec<String> {
    [
        "backlog", "to do", "open", "progress", "review", "test", "done",
    ]
    .map(String::from)
    .to_vec()
}

/// A hand-edited `[agent_env]` may hold unquoted numbers or booleans
/// (`PORT = 8080`). Take any scalar as its text and skip arrays and tables, so
/// one odd value does not fail the whole config and reset it to defaults.
fn scalar_strings<'de, D>(d: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, toml::Value>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|(k, v)| {
            let s = match v {
                toml::Value::String(s) => s,
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Float(f) => f.to_string(),
                toml::Value::Boolean(b) => b.to_string(),
                toml::Value::Datetime(dt) => dt.to_string(),
                toml::Value::Array(_) | toml::Value::Table(_) => return None,
            };
            Some((k, s))
        })
        .collect())
}

/// A `YYYY-MM-DD` day (unpadded parts are accepted) with a four-digit year;
/// day strings compare correctly only in this form.
pub fn parse_day(s: &str) -> Option<chrono::NaiveDate> {
    use chrono::Datelike;
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .ok()
        .filter(|d| (1000..=9999).contains(&d.year()))
}

/// Hand-edited `[[days_off]]` entries may use TOML dates, unpadded days or
/// miss a field: keep the valid ones in canonical form and skip the rest, so
/// one odd entry does not fail the whole config and reset it to defaults.
fn lenient_days_off<'de, D>(d: D) -> Result<Vec<DayOff>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = toml::Value::deserialize(d)?;
    let text = |v: Option<&toml::Value>| match v? {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Datetime(dt) => Some(dt.to_string()),
        _ => None,
    };
    let mut days: Vec<DayOff> = raw
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let label = e.get("label").and_then(|l| l.as_str()).unwrap_or("");
            let from = text(e.get("from"))?;
            // No `to` is one day, as the form treats an empty To.
            let to = e.get("to").map_or(Some(from.clone()), |v| text(Some(v)))?;
            DayOff::new(&from, &to, label).ok()
        })
        .collect();
    sort_days_off(&mut days);
    Ok(days)
}

impl Config {
    /// The folder of the repositories; written by hand it may begin with `~`.
    pub fn root(&self) -> Option<PathBuf> {
        self.repo_root.as_deref().map(expand_tilde)
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            jira_url: String::new(),
            repo_root: None,
            jira_insecure_tls: false,
            bitbucket_url: String::new(),
            bitbucket_insecure_tls: false,
            agent_env: BTreeMap::new(),
            status_order: default_status_order(),
            analysis: AnalysisConfig::default(),
            pipeline: PipelineConfig::default(),
            days_off: Vec::new(),
        }
    }
}

/// zsh parameters that `export NAME=value` cannot set: read-only, special
/// arrays and hashes, and ID variables. The launch shell is zsh, and a failed
/// assignment there aborts it before any error handler runs.
const ZSH_RESERVED: &[&str] = &[
    "ARGC",
    "EGID",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "EUID",
    "GID",
    "HISTCMD",
    "LINENO",
    "PPID",
    "TTYIDLE",
    "UID",
    "ZSH_EVAL_CONTEXT",
    "ZSH_SUBSHELL",
    "aliases",
    "argv",
    "builtins",
    "cdpath",
    "commands",
    "dis_aliases",
    "dis_builtins",
    "dis_functions",
    "dis_functions_source",
    "dis_galiases",
    "dis_patchars",
    "dis_reswords",
    "dis_saliases",
    "epochtime",
    "errnos",
    "fignore",
    "fpath",
    "funcfiletrace",
    "funcsourcetrace",
    "funcstack",
    "functions",
    "functions_source",
    "functrace",
    "galiases",
    "history",
    "historywords",
    "jobdirs",
    "jobstates",
    "jobtexts",
    "keymaps",
    "langinfo",
    "mailpath",
    "manpath",
    "mapfile",
    "module_path",
    "modules",
    "nameddirs",
    "options",
    "parameters",
    "patchars",
    "path",
    "pipestatus",
    "psvar",
    "reswords",
    "saliases",
    "signals",
    "status",
    "sysparams",
    "termcap",
    "terminfo",
    "userdirs",
    "usergroups",
    "widgets",
    "zsh_eval_context",
    "zsh_scheduled_events",
    // Defined once a module is loaded (zsh/parameter, zsh/watch, zsh/curses,
    // ZLE), which a user's .zprofile may do.
    "dirstack",
    "watch",
    "zcurses_attrs",
    "ZCURSES_COLOR_PAIRS",
    "zcurses_colors",
    "ZCURSES_COLORS",
    "zcurses_keycodes",
    "zcurses_windows",
    "zle_bracketed_paste",
];

pub fn zsh_reserved(name: &str) -> bool {
    ZSH_RESERVED.contains(&name)
}

/// `^[A-Za-z_][A-Za-z0-9_]*$` and not a zsh-reserved parameter.
pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !zsh_reserved(name)
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Poison-tolerant lock: a panicked holder must not wedge the app.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The guard when `m` is free (a poisoned lock is recovered), `None` while
/// someone else holds it.
pub fn try_lock<T>(m: &std::sync::Mutex<T>) -> Option<std::sync::MutexGuard<'_, T>> {
    match m.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// PATH for child processes. Finder-launched apps get a minimal PATH, so
/// Homebrew's directories are prepended to whatever is inherited.
pub fn augmented_path() -> std::ffi::OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let dirs = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
    .into_iter()
    .chain(std::env::split_paths(&inherited));
    std::env::join_paths(dirs).unwrap_or(inherited)
}

pub fn load_config(path: &Path) -> Config {
    let mut cfg: Config = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str::<toml::Table>(&s).ok())
        .and_then(|t| migrate_repo_roots(t).try_into().ok())
        .unwrap_or_default();
    // As they are saved now: whether an address is another one is told by it.
    for url in [&mut cfg.jira_url, &mut cfg.bitbucket_url] {
        *url = url.trim().trim_end_matches('/').to_string();
    }
    cfg
}

/// `repo_roots = [...]` (several folders) became `repo_root`: keep the first
/// folder unless `repo_root` is already set, and drop the old key.
fn migrate_repo_roots(mut t: toml::Table) -> toml::Table {
    if let Some(old) = t.remove("repo_roots") {
        let first = old.as_array().and_then(|a| a.first()).cloned();
        if let (false, Some(first)) = (t.contains_key("repo_root"), first) {
            t.insert("repo_root".into(), first);
        }
    }
    t
}

pub fn save_config(path: &Path, cfg: &Config) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = toml::to_string_pretty(cfg).map_err(io::Error::other)?;
    std::fs::write(path, s)
}

pub fn config_path() -> PathBuf {
    home_dir().join("Library/Application Support/jirmux/config.toml")
}

pub fn worktrees_root() -> PathBuf {
    home_dir().join(".jirmux/worktrees")
}

pub fn analysis_root() -> PathBuf {
    home_dir().join(".jirmux/analysis")
}

pub fn expand_tilde(p: &Path) -> PathBuf {
    if p == Path::new("~") {
        return home_dir();
    }
    match p.strip_prefix("~") {
        Ok(rest) => home_dir().join(rest),
        Err(_) => p.to_path_buf(),
    }
}

const KEYRING_SERVICE: &str = "jirmux";
/// Accounts of the Keychain service.
pub const JIRA_TOKEN: &str = "jira-token";
pub const BITBUCKET_TOKEN: &str = "bitbucket-token";

pub fn get_token(account: &str) -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, account)
        .ok()?
        .get_password()
        .ok()
        .filter(|t| !t.is_empty())
}

pub fn set_token(account: &str, t: &str) -> Result<(), String> {
    keyring::Entry::new(KEYRING_SERVICE, account)
        .map_err(|e| e.to_string())?
        .set_password(t)
        .map_err(|e| e.to_string())
}

/// Forgets the token; there may be none.
pub fn delete_token(account: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, account).map_err(|e| e.to_string())?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_missing_returns_default() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = load_config(&tmp.path().join("nope.toml"));
        assert_eq!(cfg, Config::default());
        assert_eq!(cfg.repo_root, None);
    }

    fn load_text(text: &str) -> Config {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        load_config(&path)
    }

    #[test]
    fn analysis_defaults_when_table_missing() {
        let cfg = load_text("jira_url = \"x\"\n");
        assert_eq!(cfg.analysis, AnalysisConfig::default());
        assert!(cfg.analysis.enabled);
        assert_eq!(cfg.analysis.jira_mcp_server, "atlassian");
    }

    #[test]
    fn analysis_partial_table_keeps_other_defaults() {
        let cfg = load_text("jira_url = \"x\"\n[analysis]\nconcurrency = 3\n");
        assert_eq!(cfg.analysis.concurrency, 3);
        assert_eq!(cfg.analysis.deep_max_turns, 200);
        assert_eq!(cfg.analysis.select_model, "sonnet");
    }

    #[test]
    fn pipeline_defaults_fill_a_partial_table() {
        let cfg = load_text("jira_url = \"x\"\n");
        assert_eq!(cfg.pipeline, PipelineConfig::default());
        let cfg = load_text("jira_url = \"x\"\n[pipeline]\ntasks = 5\n");
        assert!(cfg.pipeline.auto);
        assert_eq!(cfg.pipeline.tasks, 5);
        assert_eq!(cfg.pipeline.architects, 2);
    }

    #[test]
    fn legacy_repo_roots_takes_first() {
        let cfg = load_text("jira_url = \"x\"\nrepo_roots = [\"/a\", \"/b\"]\n");
        assert_eq!(cfg.repo_root, Some(PathBuf::from("/a")));
        assert_eq!(cfg.jira_url, "x");
    }

    #[test]
    fn legacy_empty_repo_roots_is_none() {
        let cfg = load_text("jira_url = \"x\"\nrepo_roots = []\n");
        assert_eq!(cfg.repo_root, None);
        assert_eq!(cfg.jira_url, "x");
    }

    #[test]
    fn repo_root_wins_over_legacy() {
        let cfg = load_text("jira_url = \"x\"\nrepo_root = \"/n\"\nrepo_roots = [\"/o\"]\n");
        assert_eq!(cfg.repo_root, Some(PathBuf::from("/n")));
    }

    #[test]
    fn save_writes_only_repo_root() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut cfg = load_text("jira_url = \"x\"\nrepo_roots = [\"/a\"]\n");
        save_config(&path, &cfg).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("repo_root = \"/a\""), "{text}");
        assert!(!text.contains("repo_roots"), "{text}");

        cfg.repo_root = None;
        save_config(&path, &cfg).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("repo_root"), "{text}");
        assert_eq!(load_config(&path).repo_root, None);
    }

    #[test]
    fn bad_days_off_entries_are_skipped_not_the_config() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            r#"jira_url = "https://j"

[[days_off]]
from = 2026-12-24
to = "2026-12-25"
label = "Vacation"

[[days_off]]
from = "2026-12-31"

[[days_off]]
from = "2026-1-5"
to = "2026-1-5"

[[days_off]]
from = "2026-12-28"
to = "2026-12-27"

[[days_off]]
from = "2026-12-28"
to = "10000-01-01"
"#,
        )
        .unwrap();
        let cfg = load_config(&path);
        assert_eq!(cfg.jira_url, "https://j");
        assert_eq!(
            cfg.days_off,
            vec![
                DayOff {
                    from: "2026-01-05".into(),
                    to: "2026-01-05".into(),
                    label: String::new(),
                },
                DayOff {
                    from: "2026-12-24".into(),
                    to: "2026-12-25".into(),
                    label: "Vacation".into(),
                },
                // No `to`: one day, as the form treats an empty To.
                DayOff {
                    from: "2026-12-31".into(),
                    to: "2026-12-31".into(),
                    label: String::new(),
                },
            ]
        );
    }

    #[test]
    fn config_without_days_off_loads_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "jira_url = \"https://j\"\n").unwrap();
        let cfg = load_config(&path);
        assert_eq!(cfg.jira_url, "https://j");
        assert!(cfg.days_off.is_empty());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config {
            jira_url: "https://jira.example".into(),
            repo_root: Some(tmp.path().to_path_buf()),
            jira_insecure_tls: false,
            bitbucket_url: "https://git.example".into(),
            bitbucket_insecure_tls: true,
            status_order: vec!["progress".into(), "review".into()],
            agent_env: BTreeMap::new(),
            analysis: AnalysisConfig::default(),
            pipeline: PipelineConfig::default(),
            days_off: vec![
                DayOff {
                    from: "2026-12-24".into(),
                    to: "2026-12-25".into(),
                    label: "Vacation".into(),
                },
                DayOff {
                    from: "2026-12-31".into(),
                    to: "2026-12-31".into(),
                    label: String::new(),
                },
            ],
        };
        let path = tmp.path().join("a/b/config.toml");
        save_config(&path, &cfg).unwrap();
        assert_eq!(load_config(&path), cfg);
    }

    #[test]
    fn config_without_tls_flag_loads_with_verification_on() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "jira_url = \"https://jira.example\"\nrepo_roots = [\"/r\"]\n",
        )
        .unwrap();
        let cfg = load_config(&path);
        assert_eq!(cfg.jira_url, "https://jira.example");
        assert!(!cfg.jira_insecure_tls);
        assert!(cfg.agent_env.is_empty());
        assert_eq!(cfg.status_order, default_status_order());
    }

    #[test]
    fn status_order_is_written_and_an_empty_one_stays_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.agent_env.insert("A".into(), "1".into());
        save_config(&path, &cfg).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("status_order"), "{text}");
        assert_eq!(load_config(&path), cfg);

        cfg.status_order.clear();
        save_config(&path, &cfg).unwrap();
        assert!(load_config(&path).status_order.is_empty());
    }

    #[test]
    fn agent_env_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.agent_env
            .insert("HTTP_PROXY".into(), "http://p:3128".into());
        save_config(&path, &cfg).unwrap();
        assert_eq!(load_config(&path), cfg);
    }

    #[test]
    fn agent_env_accepts_unquoted_scalars_and_keeps_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "jira_url = \"https://jira.example\"\nrepo_roots = [\"/r\"]\n\n\
             [agent_env]\nPORT = 8080\nDEBUG = true\nRATIO = 1.5\nNAME = \"x\"\n\
             LIST = [1]\nTABLE = { a = 1 }\n",
        )
        .unwrap();
        let cfg = load_config(&path);
        assert_eq!(cfg.jira_url, "https://jira.example");
        assert_eq!(cfg.repo_root, Some(PathBuf::from("/r")));
        assert_eq!(
            cfg.agent_env,
            BTreeMap::from([
                ("DEBUG".into(), "true".into()),
                ("NAME".into(), "x".into()),
                ("PORT".into(), "8080".into()),
                ("RATIO".into(), "1.5".into()),
            ])
        );
    }

    #[test]
    fn module_provided_zsh_names_are_reserved() {
        for name in [
            "dirstack",
            "watch",
            "zcurses_attrs",
            "ZCURSES_COLOR_PAIRS",
            "zle_bracketed_paste",
        ] {
            assert!(zsh_reserved(name), "{name}");
        }
    }

    #[test]
    fn valid_env_name_rules() {
        for ok in ["HTTP_PROXY", "_x", "a1"] {
            assert!(valid_env_name(ok), "{ok}");
        }
        for bad in ["", "1X", "A B", "X;rm", "A-B"] {
            assert!(!valid_env_name(bad), "{bad}");
        }
    }

    #[test]
    fn zsh_reserved_names_are_not_valid() {
        for name in [
            "status",
            "path",
            "argv",
            "PPID",
            "UID",
            "pipestatus",
            "options",
        ] {
            assert!(zsh_reserved(name), "{name}");
            assert!(!valid_env_name(name), "{name}");
        }
        for name in ["PATH", "HOME", "Status", "HTTP_PROXY"] {
            assert!(!zsh_reserved(name), "{name}");
        }
    }

    #[test]
    fn addresses_written_by_hand_are_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "jira_url = \" https://jira.example/ \"").unwrap();
        assert_eq!(load_config(&path).jira_url, "https://jira.example");
    }

    #[test]
    fn tls_flag_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let cfg = Config {
            jira_url: "https://jira.example".into(),
            repo_root: None,
            jira_insecure_tls: true,
            bitbucket_url: String::new(),
            bitbucket_insecure_tls: false,
            status_order: vec![],
            agent_env: BTreeMap::new(),
            analysis: AnalysisConfig::default(),
            pipeline: PipelineConfig::default(),
            days_off: vec![],
        };
        save_config(&path, &cfg).unwrap();
        assert!(load_config(&path).jira_insecure_tls);
    }

    #[test]
    fn expand_tilde_works() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde(Path::new("~/x")), home.join("x"));
        assert_eq!(expand_tilde(Path::new("/abs")), PathBuf::from("/abs"));
    }
}
