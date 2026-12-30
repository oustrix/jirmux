# jirmux — notes for agents

A macOS desktop app (Tauri 2): a kanban of the active Jira sprint's tasks; each task has its own git worktrees and chats with Claude Code about it.

## Commands

- `export PATH="$HOME/.cargo/bin:$PATH"`: cargo may be missing from PATH in non-interactive shells
- `npm run check`: all checks at once, as in CI; must pass cleanly before a commit
- `npm test`: frontend tests (vitest + jsdom)
- `npm run lint` / `npm run format`: Biome (frontend lint and formatting); it leaves `src/bindings` and `src-tauri` alone
- `npm run build`: type check and frontend build
- `npm run check:rust`: backend (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`)
- `cargo test live_ -- --ignored --nocapture` (in `src-tauri`): the pipeline with the real `claude` (`pipeline/live.rs`), in throwaway repositories; it needs `claude` logged in, `revmux` and `golangci-lint` installed, costs a few turns and some hundred thousand tokens for the real reviews, and deletes what its chats leave in `~/.claude`. Run it by hand after a change of an agent's access, note or launch, or an update of Claude Code
- `npm run tauri dev`: run in a window; `npm run tauri build` builds `src-tauri/target/release/bundle/macos/jirmux.app`

## Tooling
- Rust and Node versions are pinned in `rust-toolchain.toml` and `.nvmrc`
- `.claude/settings.json`: a hook after Edit/Write formats the file (`rustfmt` for `.rs`, Biome for the frontend) and permissions for the check commands

## Read before you change

The details of each part are in a file of its own. Read it before changing that part; the rules there bind as those here do:

- `docs/agents/pipeline.md`: the factory, its agents, reviews and checks, the Inbox (`src-tauri/src/pipeline`)
- `docs/agents/chat.md`: chats, their state and what is saved about them (`src-tauri/src/chat`)
- `docs/agents/claude-access.md`: every way to run `claude` or revmux, permissions, the analysis (`src-tauri/src/analysis`, `chat/process.rs`, `chat/agent.rs`, `pipeline/revmux.rs`)
- `docs/agents/diff-and-pulls.md`: the Diff and Pull requests tabs, review comments, Bitbucket (`review`, `pulls`, `git`, `bitbucket`)
- `docs/agents/voice.md`: voice typing and `scripts/whisper.sh`
- `docs/agents/release.md`: the bundle, signing, updates and releases

A new detail goes into the file of its part; `AGENTS.md` gets only what matters everywhere.

## Layout

- `src-tauri/src`:
  - `config`: config, Keychain, `home_dir`, `augmented_path`, `lock`
  - `jira`: read-only, the board and task details; `description` cleans Jira description HTML with `ammonia`
  - `sessions`: index of `~/.claude/projects`
  - `chat`: chats with Claude Code
  - `pipeline`: agents that take a task from its analysis to committed code ("factory" in the UI)
  - `analysis`: task analysis via headless `claude -p`
  - `code_index`: checks of codebase-memory-mcp and of the root's repository index
  - `worktree`: planning and making worktrees
  - `review`: the Diff tab; `pulls`: the Pull requests tab; `git`: the runner that only reads, shared by both
  - `bitbucket`: the REST client (pull requests of a branch, default reviewers, creating one; it keeps what was told); `http`: what the clients of Jira and Bitbucket share
  - `launch`: finding `claude`, its `zsh -lc` script; `proc`: output with a timeout, killing groups
  - `voice`: voice typing
  - `menu`: the app menu: "Settings…" with Cmd+, emits `open-settings`; every way to quit asks while chats work or have unsent messages: `applicationShouldTerminate:` added to Tauri's delegate
  - `commands`: thin Tauri commands, the logic lives in plain functions
- Order at startup (`lib.rs`): the analysis, the session index, then the pipelines, which find their chats only by the index, then the watcher. At quit: the pipelines first, then the chats, or the turns a quit cuts off would pass for stopped by the user; the analysis stops beside them
- `src`: `slash.ts` (which commands fit what is typed after `/`, pure); `planning.ts` (the Planning tab's model, pure: working days, plan, verdict, pace, forecast, burn-up from the changelog that `get_planning` fetches with `expand=changelog`); `api.ts` is the only place that calls `invoke`; errors arrive as `ApiError {code, message, detail?}`, codes: `not_configured`, `plan_changed`, `auth`, `tls`, `reserved_var` (`detail` holds the variable name), `open_elsewhere`, `branch_moved`, `git_failed` (`detail` holds git's lines), `agent_changed` (an agent's file differs from the one the form was made from), `no_model`, `no_mic_access`, `no_mic`, `no_speech`, the codes of `ChatError`, `error`
- DTOs serialize in snake_case; ts-rs generates their TS types (`#[derive(TS)] #[ts(export)]`) into `src/bindings` during `cargo test`, never write or edit them by hand; mark new DTOs with `TS` too, `i64`/`u64` via `#[ts(type = "number")]`; command arguments are camelCase in JS
- The Inbox (where the app starts), the board, Planning and the open task are pages of one strip (`Pager`, CSS scroll snapping), switched with a two-finger swipe; a task sits to the right of the view it was opened from and is unmounted once it has slid away. The views stay mounted; Planning polls only while on screen (`usePoll`'s `active`), the board's poll in `App` always runs, as the open task depends on it. Whatever a swipe would lose (a dialog in a task) puts `data-no-swipe` on its element
- There is one repository root (`Config.repo_root`), with no default; paths are built from `Config::root()`, which expands `~`
- jirmux creates worktrees at `~/.jirmux/worktrees/<KEY>/<repo>` with a branch named exactly `<KEY>`, but folders and branches made by hand differ: `worktree::task_repos` finds a worktree's repository through its `.git` file

## Rules

- Jira is read-only: `GET /rest/api/2/search`, `/rest/api/2/field` and images from the task description on the Jira host (`JiraClient::render_description`)
- Production code runs only these git commands: `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`, and in `review` also `diff`, `log`, `reflog show`, `merge-base`, `ls-files`, and in `pulls` `for-each-ref`, `rev-list`, `log`, `status` (without optional locks), `remote get-url`, `config --get`, `check-ref-format`, `push`, `branch --set-upstream-to`, `fetch --prune`; the pipeline adds none: it plans and makes worktrees through `worktree` and asks `pulls::uncommitted` (`status --porcelain --untracked-files=normal`) before an approval and after a step that may change files or run commands, and reads `rev-parse HEAD` of the worktrees; for the review it asks `merge-base --is-ancestor`, and for stored data it reads the `diff` since the start of the task (`review::patch_since`); test fixtures may run any
- Bitbucket is written to only by `Bitbucket::create`: one `POST` of a pull request on the user's click on Create, with what stood in the form. Its token is in the Keychain (account `bitbucket-token`) and is never sent to another host. The MCP servers' files are not touched
- `git push` and `git fetch` run only on the user's click in the Pull requests tab, never for an agent (a chat's note tells it not to push, the pipeline's agents are denied it). A push is never forced, sends the commit the user saw to a named branch, runs in the branch's worktree (hooks look at the files there), goes only to `origin`, never to a base branch, and is refused when the branch has moved from the commit the user saw. Neither may wait for a prompt (`BatchMode=yes`, `GIT_TERMINAL_PROMPT=0`)
- Claude Code configs (`~/.claude.json`, `~/.claude/settings.json`, `~/.claude/skills`, `~/.claude/agents`) are only read (`~/.claude.json` is the source of the `--mcp-config` of the analysis and of Read agents: a temporary `0600` file, deleted once `claude` ends); from `codebase-memory-mcp` only `--version`, `daemon status`, `cli list_projects`, `cli index_repository`, always with `CBM_DISABLE_UPDATE_CHECK=1`; jirmux never runs `install`
- `claude` is run for work in four ways that share no permissions: the analysis (only reads), the reviewers of revmux (only read), the user's chats (the user's own settings) and the pipeline's agents (an access level each). Never widen what one may do as a side effect of another change: read `docs/agents/claude-access.md` first
- The tokens are stored only in the Keychain (service `jirmux`, accounts `jira-token` and `bitbucket-token`), never in a file, and each goes only to the address it was entered for: a changed URL needs a new token (`token_for`), and a failure while saving never pairs one with another address (`save_connection`)
- A worktree is created only after the user confirms (approving a solution, or the repositories a step asks for, confirms the worktrees its card lists; handing a task over confirms those the rule may make: `places::by_rule`, new branches from the default one in repositories its analysis picked); the backend re-plans and refuses (`plan_changed`) if the plan differs from the confirmed one
- Use `config::augmented_path()` for git subprocesses and for finding `claude`: launched from Finder, PATH is minimal
- Strings in the UI (and backend error texts shown in it) are in English
- The CSP is set in `tauri.conf.json` (`app.security.csp`); do not load external resources in the frontend
- The tests of a large file are in a `tests.rs` of its folder (`engine.rs` → `engine/tests.rs`); a small one keeps them inside
- Tests make executables only with `testing::script`: macOS checks each new one for about 0.3 s, one at a time
- Code, comments, docs and commit messages are in English
