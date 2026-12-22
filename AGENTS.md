# jirmux — notes for agents

A macOS desktop app (Tauri 2): a kanban of the active Jira sprint's tasks; each task has its own git worktrees and chats with Claude Code about it.

## Commands

- `export PATH="$HOME/.cargo/bin:$PATH"`: cargo may be missing from PATH in non-interactive shells
- `npm run check`: all checks at once, as in CI; must pass cleanly before a commit
- `npm test`: frontend tests (vitest + jsdom)
- `npm run lint` / `npm run format`: Biome (frontend lint and formatting); it leaves `src/bindings` and `src-tauri` alone
- `npm run build`: type check and frontend build
- `npm run check:rust`: backend (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`)
- `npm run tauri dev`: run in a window; `npm run tauri build` builds `src-tauri/target/release/bundle/macos/jirmux.app`

## Tooling
- Rust and Node versions are pinned in `rust-toolchain.toml` and `.nvmrc`
- `.claude/settings.json`: a hook after Edit/Write formats the file (`rustfmt` for `.rs`, Biome for the frontend) and permissions for the check commands

## Layout

- `src-tauri/src`: `config` (config, Keychain, `home_dir`, `augmented_path`, `lock`), `jira` (read-only: the board and task details), `description` (cleaning Jira description HTML with `ammonia`), `sessions` (index of `~/.claude/projects`), `chat` (chats: `manager` owns processes, state and requests, `feed` turns the transcript and the live stream into the same items, `diff` the lines an edit changes (`structuredPatch` of its result, the call's arguments before it), `process` runs `claude`, `context` builds what a chat knows from the start, `agents` finds chats open elsewhere, `model` the model chosen for each chat and the requests that switch it, `account` the models, defaults, commands and limits Claude Code tells, `notify` macOS notifications (`UNUserNotificationCenter`; none outside an app bundle, so not in `tauri dev`), `commands`), `code_index` (checks of codebase-memory-mcp and of the root's repository index), `worktree`, `launch` (finding `claude`, its `zsh -lc` script, opening a chat through `rex run`), `proc` (output with a timeout, killing groups), `analysis` (task analysis via headless `claude -p`, files `~/.jirmux/analysis/<KEY>.{md,json,log}`; the Analysis tab, events `analysis-progress` (a task's state) and `analysis-queue` (the queue moved)), `menu` (the app menu: "Settings…" with Cmd+, emits `open-settings`; "Quit jirmux" asks while chats work or have unsent messages), `commands` (thin Tauri commands, the logic lives in plain functions)
- `src`: `slash.ts` (which commands fit what is typed after `/`, pure); `planning.ts` (the Planning tab's model, pure: working days, plan, verdict, pace, forecast, burn-up from the changelog that `get_planning` fetches with `expand=changelog`); `api.ts` is the only place that calls `invoke`; errors arrive as `ApiError {code, message, detail?}`, codes: `not_configured`, `plan_changed`, `auth`, `tls`, `reserved_var` (`detail` holds the variable name), `open_elsewhere`, `running`, the codes of `ChatError`, `error`
- DTOs serialize in snake_case; ts-rs generates their TS types (`#[derive(TS)] #[ts(export)]`) into `src/bindings` during `cargo test`, never write or edit them by hand; mark new DTOs with `TS` too, `i64`/`u64` via `#[ts(type = "number")]`; command arguments are camelCase in JS
- The board, Planning and the open task are pages of one strip (`Pager`, CSS scroll snapping), switched with a two-finger swipe; a task sits to the right of the view it was opened from and is unmounted once it has slid away. Both views stay mounted; Planning polls only while on screen (`usePoll`'s `active`), the board's poll in `App` always runs, as the open task depends on it. Whatever a swipe would lose (a dialog in a task) puts `data-no-swipe` on its element
- There is one repository root (`Config.repo_root`), with no default
- A chat belongs to a task when its cwd is `~/.jirmux/worktrees/<KEY>` (chats started in jirmux) or anything inside it (older sessions, one repository each); the UI says "chat", never "session"
- jirmux creates worktrees at `~/.jirmux/worktrees/<KEY>/<repo>` with a branch named exactly `<KEY>`, but folders and branches made by hand differ: `chat::context::task_repos` finds a worktree's repository through its `.git` file
- The backend owns running chats: a snapshot (`get_chat`), then numbered `chat-update` events (`useChat`). A message sent during a turn goes to Claude Code's own queue; `ChatMeta.queue` is jirmux's copy, followed through `command_lifecycle` (`held`: given back after a stop, a denial or a dead process, sent again only by the user). Nothing about a running chat may live only in the UI; drafts and half-given answers are kept by `useKept`
- What needs the user is derived in one place, `Manager::tell_news`: an open request, or a turn that ended and was not looked at (`ChatMeta.unseen`; not after a stop, nor when a waiting message goes on). It notifies once per change, except for the watched chat: the one mounted in `ChatView` while the window has the focus (`useWatched` → `watch_chat`). `active_chats` feeds the board cards, `ChatSwitcher` (Cmd+J, in every page's header) and the "Not on the board" strip; `openChat` in `App` is the only way to open a chat from outside its task

## Rules

- Jira is read-only: `GET /rest/api/2/search`, `/rest/api/2/field` and images from the task description on the Jira host (`JiraClient::render_description`)
- Production code runs only these git commands: `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`; test fixtures may run any
- Claude Code configs (`~/.claude.json`, `~/.claude/settings.json`, `~/.claude/skills`, `~/.claude/agents`) are only read (`~/.claude.json` is the source of the analysis's `--mcp-config`: a temporary `0600` file, deleted after the launch); from `codebase-memory-mcp` only `--version`, `daemon status`, `cli list_projects`, `cli index_repository`, always with `CBM_DISABLE_UPDATE_CHECK=1`; jirmux never runs `install`
- There are two ways to run `claude` for work, and they share no permissions: the analysis (read-only sandbox, below) and the chats (`chat::process::chat_args`: the user's own settings, hooks, skills and MCP servers; may change files; permission requests go to the user). `claude agents --json` is only read, to find chats open elsewhere; `chat::account::fetch` asks a short `claude -p` for the models, defaults, commands and limits and never sends it a message (no hooks, MCP servers or saved session)
- A chat gets `--system-prompt-snapshot off`: otherwise a resumed chat keeps the context it was started with
- The analysis (headless `claude -p`) only reads. The security boundary: `--permission-mode dontAsk` rejects everything not on the `--allowedTools` whitelist; `--disallowedTools` adds explicit bans (Jira/Confluence write tools, codebase-memory-mcp write tools, `Bash(git * --output*)`). Flags `--no-session-persistence --strict-mcp-config --setting-sources "" --settings '{"disableAllHooks":true}'` (no user, project or local settings widen the permissions), `--tools` without Write/Edit; Bash only in step 2 and only `git -C <repo> {log,show,blame,diff,ls-files,rev-parse} *`; the agent's git never writes the user checkout's `.git/index`: `GIT_OPTIONAL_LOCKS=0` keeps `git status` from taking `index.lock` and refreshing the index, `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=diff.autoRefreshIndex GIT_CONFIG_VALUE_0=false` keeps `git diff` from refreshing and rewriting it (exported after the user's variables); MCP (codebase-memory, Jira) read-only. `claude` is launched by the absolute path found the way `rex` is (`launch::find_claude`: `augmented_path()`, `~/.local/bin`, `~/.claude/local`, the newest Node version in `~/.nvm`), and its directory is prepended to PATH
- Only jirmux writes the analysis result (`~/.jirmux/analysis`, directory `0700`, files `0600`); the agent creates no files; Jira stays read-only
- The permission mode of each chat is kept in `~/.jirmux/chat-modes.json` (`0600`) whenever it changes; a mode the transcript records later wins: Claude Code records a mode only with the next message
- The model and effort chosen for a chat are kept in `~/.jirmux/chat-models.json` (`0600`) and passed as `--model`/`--effort`; a chat without a choice gets neither, and `~/.claude/settings.json` is never written. A model used elsewhere or typed as `/model` wins, like a mode. `set_model` is answered late: ask `get_settings` only after its answer
- Deleting a chat (right click on it in the list) only hides it: its id goes to `~/.jirmux/hidden-chats.json` (`0600`) and jirmux never shows it again; the transcript in `~/.claude/projects` is not touched. A chat that works or waits for the user cannot be deleted
- The token is stored only in the Keychain (service `jirmux`, account `jira-token`), never in a file
- A worktree is created only after the user confirms; the backend re-plans and refuses (`plan_changed`) if the plan differs from the confirmed one
- Use `config::augmented_path()` for git subprocesses and for finding `rex`: launched from Finder, PATH is minimal
- Strings in the UI (and backend error texts shown in it) are in English
- The bundle is signed ad hoc as a whole (`bundle.macOS.signingIdentity: "-"`): with only the binary signed by the linker, macOS refuses its notifications without a word. It refuses those of an app run from a temporary folder too
- The CSP is set in `tauri.conf.json` (`app.security.csp`); do not load external resources in the frontend
- Releases and updates: `tauri-plugin-updater`, endpoint `releases/latest/download/latest.json`, pubkey in `plugins.updater.pubkey`; `scripts/release.sh X.Y.Z` makes a release (bumps versions, commits, tags, does not push), `.github/workflows/release.yml` builds on a `v*` tag; the frontend calls plugins only through `src/updater.ts` and `src/dialog.ts`
- Code, comments, docs and commit messages are in English
