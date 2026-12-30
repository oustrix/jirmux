# jirmux

A macOS desktop app (Tauri 2): a kanban board of your tasks in the active Jira sprint. Each task has its own git worktrees and chats with Claude Code, which discusses the task and changes the code. Jira is used read-only.

## Requirements

- Rust (via [rustup](https://rustup.rs))
- Node.js and npm
- Claude Code CLI (`claude`), logged in
- [revmux](https://github.com/umputun/revmux), for the review step of the factory; without it each task asks whether to go on without a review
- [golangci-lint](https://golangci-lint.run), for the Lint step of the factory, which runs only in repositories with a `.golangci.yml`; without it such a task asks whether to go on without the linter

## Development and build

```sh
npm install
npm run tauri dev      # run in development mode
npm run tauri build    # build the .app
```

The build also compiles whisper.cpp for voice typing (`scripts/whisper.sh`, once, about a minute; without CMake it takes one from PyPI for itself). To have voice typing in `tauri dev`, run the script by hand.

The built app: `src-tauri/target/release/bundle/macos/jirmux.app`.

All checks, as in CI: `npm run check` (Biome, `cargo fmt/clippy/test`, `npm test`, the frontend build). Frontend formatting: `npm run format`.

Rust and Node versions are pinned in `rust-toolchain.toml` and `.nvmrc`. ts-rs generates the DTO TypeScript types in `src/bindings` from the Rust structs during `cargo test`: after changing a DTO, run the tests and commit the updated files.

## First run

A settings screen opens: enter the Jira URL and a personal access token (PAT). The token is stored only in the macOS Keychain (service `jirmux`, account `jira-token`) and is never written to a file. Settings can be opened later from the app menu (jirmux → Settings…) or with Cmd+,. The board refreshes automatically every 10 seconds.

Tasks in a column are grouped and coloured by kind: Dev (`Change task`), Analytics (`Process task`, or `[Аналитика]` / `[Analytics]` in the summary), Bug (`Bug`) and Other (everything else, labelled with its Jira type). Within a group tasks keep Jira's rank order.

Click a column's header to collapse it, for example to hide closed tasks, and click again to expand it. jirmux remembers collapsed statuses.

jirmux opens on the Inbox: everything that waits for you, one row for each task, with what holds work first and what is ready (for a pull request, or as analytics) below. Beside the list is what you need to deal with a row: the decisions of a solution, the chat that asks, the tests that were found missing. The next row follows once one is dealt with; Up and Down move between them. The number on the tab counts what holds work. A task that is ready stays there until you press "Remove from Inbox" or it is done in Jira.

The Planning tab (next to Board in the top bar) shows how your tasks of the active sprint go against a plan spread evenly over its working days: behind, on track or ahead, the pace needed against your pace so far, a forecast of when everything is done, a burn-up chart built from the issues' history, and the remaining tasks by priority. A task counts as done only in a status of the Done category. Saturdays and Sundays are never working days; add holidays and vacations there with "+ Add day off".

The Chats tab of a task holds its chats with Claude Code. A chat belongs to the task, not to a repository: it runs in the task's folder and knows the task, its analysis and the repositories the analysis suggests. Repositories are added under the list of chats, each as a git worktree. Claude works with your own Claude Code settings, skills and MCP servers; new chats start in the Auto permission mode and with your default model. The model and effort of a chat are switched in its message field; below it are its context and your 5-hour and 7-day limits. Typing `/` offers your commands and skills. Permission requests, questions and plans appear in the chat. A message sent while Claude works is read after its current step; until then it can be edited or removed. A chat goes on when you leave its page. It is an ordinary Claude Code session, so it can be continued in a terminal, and sessions started in a terminal inside the task's folder show up here. To delete a chat, right click it in the list and pick Delete Chat (stop it first if Claude is working): jirmux only hides it (its id goes to `~/.jirmux/hidden-chats.json`), Claude Code keeps the transcript, so `claude --resume` still finds it.

Messages can be spoken: hold Space in the message field, speak and let go, or click the microphone to start and to stop (Escape cancels, 5 minutes at most). The text appears where the caret is and is never sent by itself. Speech is expected in Russian with English terms and is recognised on this Mac by [Whisper](https://github.com/ggml-org/whisper.cpp): the first use offers to download its model (1.1 GB), and each recognition takes about 2.2 GB of memory for a few seconds. macOS asks for access to the microphone at the first use.

The factory lets agents do a task; the Factory tab shows how far they are. Once the task is analysed, the Architect reads the code and proposes a short solution. Nothing is changed until you click To factory. In the tab, with the solution before you, the click approves it with the options and worktrees chosen there: the card shows the solution, its open questions and the worktrees that will be made, with the branch each starts from. You can also send it back with a comment, or discuss it in the Architect's chat. After the approval the Implementer writes the code in those worktrees and commits it; if it needs another repository, it asks. Meanwhile Unit QA plans what the unit tests must check; the Implementer gets the plan and writes the tests, and Unit QA then runs them and checks every point of the plan. Beside it, [revmux](https://github.com/umputun/revmux) reviews the commits: several Claude reviewers look at them, and each finding is verified. In repositories with a `.golangci.yml` the Lint step runs `golangci-lint` on the new code. Manual QA plans what a person has to try on the stand, from the solution alone while the code is written, and then compares the plan with the code: it makes the steps exact, and what contradicts the solution is a finding too. It runs nothing itself; "Ready for you" has the plan with a Copy for Jira. What was found goes back by itself (below); when that stops, you decide: Send to Implementer or Accept as it is (or Check again, for what the tests miss). The Implementer may dispute a finding of the review or of Manual QA; you then agree with it or have it fixed. "Ready for you" sums up what was done and where it differs from the solution; the Diff and Pull requests tabs take it from there. If the branch changes later, the step says so, and Check again checks the new commits.

A task of analytics (`[Аналитика]` or `[Analytics]` in its summary, or the type Process task) goes another way: it ends in a text, not in code, and no worktree or branch is made for it. The Analyst starts from the analysis and looks further: who calls what, which tables, topics and settings are touched, what earlier issues and Confluence pages say, in all your repositories. It brings how things work now, numbered points to discuss, and the text for Jira. "Discuss" on a point begins a message about it in the Analyst's chat; what you agree on there gets into the text. Only you accept it, also with points still open. "Copy" puts the text on the clipboard for both modes of Jira's editor; jirmux writes nothing to Jira itself. If a task becomes one of analytics only later, To factory begins it anew with these steps (Start over in the Factory tab, if you had handed it over already), unless its solution was already approved.

**To factory** is the only way a task is taken on. On a task's card on the board, or in its Factory tab before there is a solution, it hands the task over: it then goes from its solution to a branch that is ready for a pull request by itself, and you are asked only about what is yours. The Architect lists the decisions its solution makes. jirmux accepts the solution without you when every one of them has a recommendation, can be undone later and stays inside the task, there are no open questions, its analysis is of the task as it is now and was not made again since you handed it over, you have not discussed the solution or sent it back without getting another, and all it needs are new worktrees in the repositories its analysis picked. Otherwise the solution waits in the Inbox, says why, and is yours from then on. A solution that tells of a migration or of deleting stored data always waits for you, and so does code that turns out to contain one: before anything runs it. What the checks find goes back to the Implementer by itself, three rounds at most, and later rounds only for grave findings; if that does not help, nothing new was committed, the task has changed or the reviews have used up their tokens, you are asked. A large task in several repositories may be divided: the Architect proposes a part for each repository and which waits for which, the card shows them, and each part gets an Implementer of its own, and at most three begin side by side; the checks then look at the whole. The decisions stay listed with who took them, and "Change…" takes another option also later: the agents are told and do again what has to be done again. Push and pull requests stay behind your click. A task you have not handed over only prepares its solution: its card says so, but it does not notify and is not in the Inbox.

The agents work in ordinary chats of the task: open one to see what it does, answer a question or correct it. The Architect, the Analyst and Manual QA can only read. Unit QA reads too, and runs the test commands listed in its settings; these run the code of the worktrees as you, without a sandbox. The reviewers only read. The Implementer works with your own settings, skills and MCP servers, but may not push, fetch, make worktrees, write to Jira or Confluence or create, change, review or comment on pull requests. Pause lets the running step finish and starts no other, Stop interrupts it, Continue goes on from there, also after a restart of jirmux. Close is for a task you do not want done: its agents stop, with what they still run in the background; their chats, the worktrees and the code stay, and only To factory begins anew for the task. The Inbox, the board's cards, `Chats ▾` and notifications tell when a task needs you; a paused one that is done in Jira does not.

Settings → Agents holds the prompt, model, access, skills and MCP servers of each agent, and the test commands of one that runs tests (one that succeeds counts as proof, so list nothing else); Settings → Factory, whether solutions are prepared by themselves after an analysis (on by default), how many work at the same time, how many tokens the reviews of one task may use, and whether revmux was found. Without revmux the code is not reviewed until you say to go on without. A task that has started keeps the agents it started with.

The Diff tab of a task shows what its branches change, one repository at a time: the whole branch with uncommitted changes, only the uncommitted ones, or a single commit. The base branch is found automatically and can be changed. The list follows Claude's edits every 3 seconds. Keys: `j`/`k` next and previous file, `[`/`]` hunks, `s` split view, `c` changes only, `v` viewed. `vendor` and `node_modules` are folded; `.revmux` is not shown.

Review comments are written there too: click a line number, or drag over several, and save with Cmd+Enter. They wait in the app, also over a restart, and follow their lines while the code changes. "Send to chat" sends the comments of all repositories as one message with files, lines and code, and removes them from the diff. A file marked as viewed keeps the mark until its content changes. An edit in a chat has a link "Open in Diff".

The Pull requests tab shows the way of each branch of the task to the default branch, in all of its repositories: the commits to push, the uncommitted files and the pull requests. The way is found from the repository's history: through `test` to `master`, or straight to `master`; the target of the first pull request can be changed. Push runs only on your click, never by force and never to a base branch. A branch `<KEY>` becomes `feature/<KEY>` on `origin` unless you change the name before the first push. What is merged is known as of the last fetch: Refresh runs `git fetch --prune`.

Pull requests come from Bitbucket Server / Data Center once it is connected in Settings → Bitbucket: its URL and an HTTP access token with the permission to write to repositories (kept in the Keychain, account `bitbucket-token`). Jirmux asks for them when the tab opens and on Refresh. "Create pull request" opens a form with a suggested title, the list of commits and the default reviewers; nothing is sent before you click Create. Without the connection the rest of the tab works as before.

Chats in the task's folder share the auto memory of the repository root (unless `autoMemoryDirectory` is set in `~/.claude/settings.json`); sessions started inside one repository keep that repository's memory.

jirmux shows which chats need you: a task's card on the board has the state of its most urgent chat (needs you, failed, finished, working), and `Chats ▾` (Cmd+J) in every page's header lists the active chats and opens one. A finished or failed chat stays there until you open it. macOS notifies you about the same, except for the chat you are looking at; clicking the notification opens the chat. jirmux asks for the permission to notify at its first start; it can be changed in System Settings → Notifications.

A two-finger swipe moves between Inbox, Board and Planning, and from an open task back to the view it was opened from.

If Jira fails with an error like `invalid peer certificate: UnknownIssuer`, its certificate is signed by a corporate authority macOS does not trust. The best fix is to trust its root certificate system-wide:

```
security add-trusted-cert -r trustRoot -p ssl -k ~/Library/Keychains/login.keychain-db <root-certificate>.pem
```

If that is not possible, settings have a "Skip Jira TLS certificate verification" checkbox. It turns verification off only for jirmux's requests to Jira, but leaves the connection open to spoofing.

## Where things live

- Config: `~/Library/Application Support/jirmux/config.toml` (`jira_url`; `repo_root`, the one folder with repositories, unset by default; an old `repo_roots` list becomes its first entry on load)
- `status_order` in the same config: the board's column order within one Jira status category (To Do / In Progress / Done). Entries match status names case-insensitively and as substrings (`progress` matches `In Progress`); the default is `["backlog", "to do", "open", "progress", "review", "test", "done"]`. Set in Settings → Column order
- The `[agent_env]` table in the same config: environment variables for agent launches (chats and task analysis), set in Settings; values are stored in plain text
- The `[analysis]` table in the same config: task analysis (headless `claude -p`, the Analysis tab). Keys and defaults: `enabled = true` (automatic analysis), `concurrency = 2` (runs at once), `select_model = "sonnet"` (the model of the repository selection step), `select_max_turns = 20` and `select_timeout_min = 5` (turns and timeout in minutes of the selection step), `deep_max_turns = 200` and `deep_timeout_min = 45` (the same for the deep analysis), `debounce_min = 10` (how many minutes edits to a To Do task must settle before it is analysed again), `jira_mcp_server = "atlassian"` (the Jira MCP server's name in `~/.claude.json`). Automatic analysis is on by default as soon as `repo_root` is set: new board tasks (except Done) are analysed right away. Turn it off with `enabled = false` in `[analysis]`; the tab's `Run` button works without it
- The `[pipeline]` table in the same config, set in Settings → Factory: `auto = true` (prepare a solution after a successful analysis), `tasks = 2` (tasks at once after the approval), `architects = 2` (Architects and Analysts at once, before it), `reviews = 1` (reviews of code at once), `review_tokens = 15` (what the reviews of a task may use before the factory asks, in millions)
- `[[days_off]]` in the same config: holidays and vacations for the Planning tab, one entry per day or range: `from = "2026-12-24"`, `to = "2026-12-25"` (inclusive; without `to` it is one day), optional `label`. Added and removed in the Planning tab; an entry that cannot be read is skipped
- Analysis: `~/.jirmux/analysis/<KEY>.md` (result), `<KEY>.json` (state), `<KEY>.log` (log of the last run)
- Factory (of two jirmux running at once, only the first has it): `~/.jirmux/pipeline/<KEY>/run.json` (state; a closed one stays beside it as `run.closed`, one that could not be read as `run.bad`), `revmux/` beside it (what the reviews were given and have said) and `commands/` (what the commands of its steps have printed), `~/.jirmux/agents/<id>.md` (agents changed or added in Settings: TOML between `---` lines, then the prompt), `~/.jirmux/pipeline.toml` (your own steps in place of the built-in ones; a step with `kind = "command"` runs a shell command, whose exit code is the verdict; it is written by hand, holds for all tasks but those of analytics, and Settings → Factory shows it or what is wrong with it)
- Voice typing: the model in `~/.jirmux/models`; recordings in `~/.jirmux/voice` only until they are recognised
- Worktrees: `~/.jirmux/worktrees/<KEY>/<repo>`, the branch is named exactly `<KEY>`

Chats are Claude Code sessions started in `~/.jirmux/worktrees/<KEY>` or inside it (by the session's `cwd`); other sessions are not shown. A chat whose folder was removed can only be read.

## Installation

1. Download `jirmux.app.tar.gz` from the [latest release](https://github.com/oustrix/jirmux/releases/latest).
2. Unpack it and move `jirmux.app` to `/Applications`.
3. Remove the quarantine flag: `xattr -dr com.apple.quarantine /Applications/jirmux.app`.
4. Open the app from Finder.

The app is not notarized, so without step 3 macOS refuses to run it. Do not run it from Downloads: macOS applies App Translocation there (the app is mounted read-only), and self-update does not work.

## Releases and updates

The app checks GitHub Releases of `oustrix/jirmux` for updates (at launch and every 6 hours) and installs them from a button in the "About" block of settings. Updates are signed with the Tauri updater key.

- The keys already exist: `~/.tauri/jirmux.key` (private, never commit it) and `~/.tauri/jirmux.key.pub`. To create them again: `npm run tauri signer generate -- -w ~/.tauri/jirmux.key`.
- The public key is in `src-tauri/tauri.conf.json`, field `plugins.updater.pubkey`. Update it when the key changes.
- In the GitHub repository settings (Settings, Secrets and variables, Actions) add two secrets: `TAURI_SIGNING_PRIVATE_KEY` (the contents of `~/.tauri/jirmux.key`) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (the key's password).
- Releasing: on `main` with a clean tree run `scripts/release.sh X.Y.Z`. The script bumps the version in `tauri.conf.json`, `package.json` (and the lock file), `Cargo.toml` (and `Cargo.lock`), commits `release vX.Y.Z` and tags `vX.Y.Z`. It pushes nothing; then run `git push origin main && git push origin vX.Y.Z`.
- What CI does: `.github/workflows/ci.yml` runs on pushes to `main` and on pull requests: Biome (`npm run lint`), `npm test`, `npm run build`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, a check that `src/bindings` is committed, and a dependency audit (`cargo audit`, `npm audit`). Dependabot sends update PRs weekly. `.github/workflows/release.yml` builds a signed `.app` on a `v*` tag and publishes a release with `latest.json` and `.app.tar.gz.sig`.
- Only builds with the real public key built in receive updates: older builds without it cannot update.
- The repository uses SHA-256 (`git rev-parse --show-object-format`), so GitHub must accept SHA-256 repositories, or pushes and Actions will not work.
- A local `npm run tauri build` works without the secrets (`createUpdaterArtifacts` is off); CI turns it on with `--config`.
