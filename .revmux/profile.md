# jirmux — review profile

## What it is
- Personal macOS desktop app (Tauri 2: Rust backend in `src-tauri/src`, React/TS frontend in `src`), single user, runs locally.
- Kanban of the user's tasks in the active Jira sprint (corporate Jira Server/DC, PAT auth); per task, git worktrees at `~/.jirmux/worktrees/<KEY>/<repo>` and chats with Claude Code. A chat is an ordinary Claude Code session that jirmux runs as a background `claude -p` process speaking `stream-json` both ways; it can also be continued in a terminal.
- `claude` runs in three ways: the task analysis (read-only sandbox), the user's chats (the user's own settings, may change files), and the chats of a pipeline's agents, with one of two accesses: Read (the analysis's boundary) or Edit (the user's settings plus bans: no push, no worktrees, no writing to Jira or Bitbucket).
- The pipeline leads a task through agents: analysis, a solution the user approves together with its worktrees, the code, a check that all is committed, ready. `src-tauri/src/pipeline`: a pure engine, one worker thread, runs saved in `~/.jirmux/pipeline`.
- Agent notes: `AGENTS.md`, and the file in `docs/agents` of each part the change touches. Plans: `docs/roadmap.md`.

## What a real failure is here
- Anything that writes to Jira (only `GET /rest/api/2/search` and `/rest/api/2/field` are allowed).
- Git doing anything beyond `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`, the read-only `diff`, `log`, `reflog show`, `merge-base`, `ls-files` of the Diff tab, and `for-each-ref`, `rev-list`, `log`, `status`, `remote get-url`, `config --get`, `check-ref-format`, `push`, `branch --set-upstream-to`, `fetch --prune` of the Pull requests tab in production code; the Diff tab writing anything in a checkout, `.git/index` included; touching the user's main checkout (checkout/reset).
- A push or a fetch without the user's click, a forced push, a push to a base branch or to another name than shown, commits pushed that the user has not seen counted; a branch shown as merged when it is not; a git process that waits for a prompt nobody sees.
- A worktree created without the user's confirmation, or different from the plan the user confirmed.
- The Jira or Bitbucket token stored anywhere but the macOS Keychain, logged, echoed, or sent to another host than the one it was entered for.
- Anything written to Bitbucket but one pull request per click on Create, with what stood in the form.
- A chat linked to the wrong task (linking is by cwd: `~/.jirmux/worktrees/<KEY>` or inside it), or resumed in the wrong directory.
- A chat whose work is lost, that runs without the user knowing, that cannot be answered or stopped, or that is shown as working when it waits for the user (and the reverse). A message sent twice. Two processes writing to one chat without the user's consent.
- A review comment lost without the user knowing, shown at a line it is not about, or sent twice; a file shown as viewed though its content changed.
- A permission granted that the user did not give, or a permission mode wider than the user chose.
- The analysis's sandbox weakened by anything done for the chats.
- An Edit agent started, or a worktree made for it, without the user's approval of exactly that solution and those worktrees; the approval card showing less than the agent is sent.
- An agent with Read access that can write, by any path (a resumed chat, a saved mode, a lost record of the chat).
- A pipeline that hangs without telling the user, tells "Ready" with uncommitted code, repeats messages to an agent without end, or goes on after Stop or Close.
- Shell injection through paths/ids/names passed to `zsh -lc` for the analysis or a chat.
- The user locked out of Settings, or the board silently stuck/blank after an error; frontend↔Tauri contract mismatches (command names, camelCase args, snake_case DTO fields, `ApiError {code, message}`).
- Breaks when launched from Finder (minimal PATH; `config::augmented_path()` exists for this).

- The microphone left on, or a recording kept or sent anywhere; text of voice typing put into another chat, or sent without the user.

## Blast radius
- One user's machine; no server, no other users. Worst cases: wrong/extra git branches or worktrees in the user's repos, lost trust in what the board shows, a leaked token.

## Reporting bar
- Report correctness, safety and contract issues above. Performance only where it is user-visible (10 s Jira poll, filesystem watcher on `~/.claude/projects`, files up to several MB).
- Skip style nits, naming taste, and "could add more tests" unless a specific untested path above can break.

## Deliberate choices (not defects)
- Read-only board: no status changes from the app.
- Polling Jira every 10 s (user's explicit choice).
- Only one sprint shown: the latest-started open sprint.
- Sessions outside `~/.jirmux/worktrees` are intentionally not shown.
- New chats start in the Auto permission mode; the `claude` process of a finished chat is stopped after 15 idle minutes, unless something would be lost with it (`Chat::rests`).
- New branch is based on the local default branch without fetch.
- Branch name is exactly the Jira key; no `feature/` prefix. On `origin` it gets `feature/<KEY>` unless the user changes it.
- "Merged" is as of the last fetch, and the tab says when that was. Pull requests are as of the last time Bitbucket was asked: when the tab opens and on Refresh; one created here is added from the server's answer.
- macOS only; UI copy is English.
- No manual refresh button: the board syncs only automatically (10 s poll, plus after saving settings). Settings open with Cmd+, (no gear button).
- A pipeline starts by itself after an analysis by default; only the Architect (Read) runs before the approval.
- The bans of Edit guard against mistakes, not against an agent that sets out to get round them.
- A final result is accepted while the agent's background work still runs; a turn without a result that ends beside it becomes a question after 10 minutes of silence.
- Known gaps are listed in `docs/roadmap.md`, stage 5.
