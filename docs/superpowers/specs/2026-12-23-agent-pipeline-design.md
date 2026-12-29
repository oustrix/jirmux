# Agent pipeline

**Why:** today a finished analysis waits until the user opens the task and leads a chat through design, code, tests and review by hand. The user wants a "factory": agents with roles take a task from its analysis to a reviewed branch, and the user decides at a few points. Later a team lead agent watches deadlines and priorities over all tasks; this document builds what it will steer.

**Decided by the user**
- After the analysis an *architect* starts by itself and briefly proposes a solution; nothing goes on until the user approves it.
- Then, side by side: an *implementer* writes the code; a *unit QA* prepares an abstract plan of unit tests (what must be checked), which goes to the implementer, and checks after the implementer that all of it holds; a *manual QA* prepares a test plan for the stand.
- A *reviewer* based on revmux reviews the implementer's work.
- jirmux's code runs the pipeline, not a model (approach A below).
- Agents (prompt, skills and so on) are configured in Settings; the pipeline is built in a visual editor, a free canvas (mockup A).
- Tilt was never set up by the user, so the manual QA only writes a plan for now.

Everything marked (call) is a proposal.

**Goals:** a check cannot be skipped by a model; the user sees where every task is and why it stands; a restart loses no finished step.

**Not goals:** a general workflow engine: no conditions, expressions or scripts inside the scheme, only the step kinds below. Several pipelines to choose from (one for now). Agents talking freely to each other.

**What would make it a failure:** more waiting for the user than today; code pushed, Jira changed or a worktree made without the user; "all green" after a check that did not really run.

## Approaches

- **A. jirmux runs the steps, each role a `claude` process of its own (picked).** Order, limits and gates are code; roles have different permissions; survives a restart. Costs the most code.
- B. One coordinator chat with subagents. Quickest, but the order lives in a prompt: a check may be skipped or declared passed; everything hangs on one context.
- C. A Claude Code dynamic workflow. The order is code, but takes no input from the user in the middle, so approvals cut it apart and the test plan cannot reach a working implementer.
- Claude Code's agent teams are out: experimental, and by the docs teammates are not spawned with `-p`, which is how jirmux runs chats.

For the scheme: a file with a read-only diagram was proposed as cheaper; the user chose a visual editor. For the editor: columns of stages were the alternative; they cannot show the late test plan or the fix loop, and a column waits for the whole one before it.

## Parts

Each part is planned, reviewed and merged by itself.

1. **Engine, architect → approval → implementer.** The scheme file, the engine, agents in Settings, the Pipeline tab with the live diagram.
2. **Checks.** Unit QA, manual QA, revmux, command steps, the fix loop.
3. **The editor.** Until then the scheme is changed in its file.

Later, each with its own design: Tilt and a manual QA that checks by itself; the team lead.

## The default pipeline

```
analysis → solution → approval ─┬→ unit plan ┄(while it works)┄► code
           architect   user     ├→ code ─┬→ check the plan ─┬→ fix loop → ready
                                │        └→ review (revmux) ┘    ┆
                                │   ◄┄┄┄┄┄ findings, 3 rounds ┄┄┄┘   ▲
                                └→ stand test plan ──────────────────┘
```

In part 1 it is `analysis → solution → approval → code → ready`. The default lives in the app; a file is written only once the user changes something, so an untouched pipeline gets the newer default with an update.

## Agents

One file per agent, `~/.jirmux/agents/<name>.md`: front matter and the prompt. Built in: Architect, Implementer, Unit QA, Manual QA; each can be edited and reset. An agent used by the pipeline cannot be deleted.

| Field | Meaning |
|---|---|
| Prompt | the role. What jirmux needs (inputs, the form of the result, the fixed rules) is added by jirmux and shown read-only under the field |
| Model, effort | as in a chat; empty: the user's defaults |
| Access | `read`, `commands`, `edit` |
| Runs as | `chat` or `run` (one-off). `edit` is always a chat, `commands` always a run (call) |
| Commands | with `commands` only: what it may run, by prefix |
| Skills | skills it must use: jirmux names their `SKILL.md`, the agent reads them first. This also works without the user's settings (call) |
| MCP servers | with `read` and `commands`: codebase-memory and Jira/Confluence, the only ones with a known list of reading tools. `edit` has all of the user's servers, as chats do |

Access levels:
- `read`: the boundary of today's analysis (`analysis::agent`), shared, not copied: `dontAsk`, a whitelist, no user settings or hooks. The architect's chat has it too, for its whole life: also after a resume, and its mode cannot be switched.
- `commands`: the same, plus Bash for the listed prefixes. Defaults: `go test`, `go vet`, `go build`, `mise run`, `make test`, `npm test` and the reading git commands. This is not a sandbox: tests run code. So jirmux compares every worktree (HEAD, status, content of changed files; ignored files do not count) before and after; a difference fails the step and is shown as "changed during this step", and nothing is reverted by itself.
- `edit`: a chat as today, in Auto mode by default, with the user's settings.

An agent's access is the most it may have; a step may lower it. The unit QA has `commands`, its planning step `read`: it runs beside the implementer, whose edits must not count as its own. The comparison and the rules on what may overlap go by the step's access.

Fixed for every agent, not configurable: no push, no writing to Jira or Confluence (denied by `--disallowedTools`, for `edit` too), no worktrees of its own. The deny list guards against mistakes, not against an agent that tries to get around it.

## The scheme

`~/.jirmux/pipeline.toml`: a list of steps with `id`, `name`, `kind`, `after = [ids]`, the position on the canvas, and by kind:

| Kind | What it does |
|---|---|
| `agent` | runs `agent` with `task` (what to do in this step); `access` when lower than the agent's; `receives = [ids]`: results delivered while it works; `result`: `solution`, `code`, `test_plan`, `test_check` or `text` |
| `approval` | shows the `solution` it follows and waits for the user |
| `revmux` | a review of every changed repository; `profile`, and `profile_after` for the rounds after the first (`final` by default) |
| `command` | one command in every changed repository, or with `when_file` (say `go.mod`) only where that file is; elsewhere it is shown as not applicable. A non-zero exit is a finding with the end of the output |
| `loop` | collects the findings of the steps before it; `back_to`, `rounds` (3) |

`analysis` and `ready` are always there, once each.

A step starts when all of its `after` are done, and gets their results and those of everything before them. Checked before saving and before a run, with the step named in the error: unknown ids and agents; cycles other than a loop's; everything reachable from `analysis` and leading to `ready`; an `approval` right after a `solution` and before any `edit` step; two `edit` steps that could run at once; an `edit` step that could run beside a `commands`, `command` or `revmux` step; `test_check` without a `test_plan` before it; `back_to` not a `code` step before the loop.

A task keeps the scheme and the agents it started with; a change applies to tasks started later. The one exception: a task still before its approval may be restarted with the new ones by a button.

## Results

A run returns its result by `--json-schema`. A chat ends its work with a fenced block `jirmux-result` holding JSON; jirmux checks it. A turn that ends without one means the agent has a question or gave up: the step "needs you", and goes on when a later turn brings a block. A block that does not fit the schema is sent back with the error, twice at most, then "needs you".

- `solution`: the text (markdown, half a page: what changes and where, why so, what is not covered), `repos` (name, why), blocking questions.
- `test_plan`: points with an id, what must be checked, and why.
- `test_check`: for each point `passed`, `failed` or `missing`, with the test's name and a note; and the commands run with their exit codes. A point without a verdict makes the check incomplete, never passed. The commands are not taken on trust: jirmux finds each in the run's stream with its outcome, and when no test command really ran in a repository that has a `passed` point, or one that failed is not mentioned, the check is incomplete. A repository without tests (say, configs) has no such points.
- `code`: per repository what was done, deviations from the solution, and in a fix round an answer to each finding: `fixed` or `disputed` with a reason. `needs_repos` (name, why) when it cannot go on without another repository.
- `text`: markdown.

## Behaviour

**Start.** A successful analysis starts the pipeline when "Start by itself" is on (the default) and the task is not done in Jira. Analyses made before the feature came do not start anything; the Pipeline tab has "Start". If the analysis is made again because the task changed: before the approval the architect gets the new one in the same chat; after it, only a banner "The task has changed".

**Approval.** The card shows the solution and the worktrees it needs. A repository where the task has a worktree keeps it, whatever its branch is called; for others the plan of `worktree::plan`, with the base branch to choose. Approve sends what the user saw: a newer solution or a changed plan refuses it (as `plan_changed` does today). A conflict or an unknown repository disables Approve and says why. "Send back" takes a comment into the architect's chat; "Discuss" opens that chat. If making one of several worktrees fails, those made stay, the approval stays open, and a second try reuses them.

A worktree that is already there may hold the user's work. With uncommitted changes Approve is disabled until they are committed or put away: the agent must not commit them. With several worktrees of one repository the card asks which. The commit each starts from is kept: the pipeline reviews and fixes only what came after it, not the user's earlier commits.

**One more repository.** When the implementer needs one, the step "needs you" with the same card for that repository alone; then the chat is told and goes on. A refusal is told too. A new solution from the architect's chat after the approval changes nothing by itself: a card offers it, and only when approved does it go to the implementer.

**Code.** The implementer is an ordinary chat of the task, titled by the step. It writes the unit tests too. The test plan is sent into the chat as soon as it is ready, in the middle of a turn if need be; the step is not done before the plan was delivered and answered by a turn. It commits by the repository's own rules; uncommitted changes at the end are sent back to be committed.

**Checks** work on the committed state, and a result holds only for the commits it was made on. Those that run code (`commands`, `command`) go one at a time within a task, revmux beside them. The unit QA gets the plan, the solution and the diff, and runs the tests itself.

**revmux** is run by jirmux: a round per repository with changes, one repository after another, `--no-tui`, in the worktree, archive in `~/.jirmux/pipeline/<KEY>/revmux`. jirmux writes `scope.md` (range from the commit the pipeline started at; if a rebase has lost it, from the base that `review` finds; and the disputed findings with their reasons, as decisions already made) and `goal.md` (the solution). Exit 0 and 1 are results, 2 is a failure. `sources.expected != reported` is not a clean review: one more try, then "needs you". Findings that count: `confirmed`, `refined`, `unverified`; the others and the open questions are only shown.

**Fix loop.** With findings, one message with all of them goes to the implementer's chat, then all checks of the loop run again. The first round sends back every severity. After it only critical and major ones start another round; new minor ones are listed on the ready page (call: revmux's own record says that minor findings never run out).

A disputed review finding does not block and is listed for the user, major ones first. jirmux does not try to recognise it in a later round: revmux is told of it, and if it comes back, the implementer may dispute it again. If a fix turn only disputed and changed nothing, the checks do not run again. A failed or missing test point and a failed command cannot be disputed. When the rounds are used up: "needs you", with "One more round", "Accept as it is" and the chat.

**Ready.** One page: the solution, what was done, the test points, disputed findings, the stand test plan (copied by a button), links to Diff and Pull requests. Pushing stays there, by the user's click. If a branch moves afterwards, the page says "Changed since the last check" and offers to check again.

**The user in between.** Pause: nothing new starts, what runs ends. Stop: runs are killed, chats interrupted; Continue starts those steps again. A failed step has "Try again", and a check also "Skip", which stays visible as skipped on the ready page. The user may write in any of the chats at any time. A message that starts a turn in the implementer's chat after its step was done opens the step again: running checks are cancelled; when the turn ends without changes, or with committed ones, the checks run again. This takes no round of the fix loop, and the turn needs no result block. After ready the checks wait for "Check again". A task that leaves the board is paused, never deleted.

**Failures.** A run ends after 30 minutes (call). A chat silent for 10 minutes while working, with nothing in the background, is marked "Silent", and the user is told; it is not killed. A usage limit pauses every pipeline until the time it resets, then they go on by themselves. Other failures are tried once more, then "needs you".

**Restart.** Finished steps stay. Interrupted `read` runs start again by themselves; everything else waits as "Interrupted" for Continue. Quitting asks when a pipeline works, as for chats.

**Limits.** Two tasks at once past the approval, two architects at once, one revmux at once in the whole app (all calls, in Settings → Pipeline). A task waiting for the user takes no place. Waiting tasks go by Jira priority, then by order. Each step shows its time and tokens, the task their sum. There is no spending cap at first: the numbers are collected to choose one. As a scale: one analysis here read about 1M tokens, the first revmux round of a real branch 2.4M.

## Screens

By the mockups (`.superpowers/brainstorm/…/pipeline-screens.html`, all screens in the app's own styles), texts in English.

- **Task → Pipeline tab**: the live diagram; under it what needs the user, or the chosen step: its state, result, rounds, a link to its chat. The buttons of a card that waits for the user stand at its top, with a line on what they will do: under a solution of half a page they would be off the screen.
- **Settings → Agents**: the list and the form, saved at once like the other settings. Today's section "Agent" (environment variables) is renamed "Claude Code", so that "Agent" and "Agents" do not stand side by side (call).
- **Settings → Pipeline**: "Start by itself", limits, from part 3 the editor: move steps, draw links from a step's right dot, add and delete, the panel of the chosen step, "Tidy up", "Reset to default". An invalid scheme cannot be saved; the error marks its step.
- **Board card and `Chats ▾`**: the pipeline's state, "needs you" first. macOS notifications: approval wanted, needs you, ready. A chat of a pipeline does not also tell about its ended turns, only about its requests.

## How it fits the code

- A new module `src-tauri/src/pipeline`: the scheme and its checks, the engine's decisions (pure: state and event in, state and actions out, tested without processes), the store, the runner with side effects, revmux, commands. The engine alone changes the state of a task's pipeline.
- `~/.jirmux/pipeline/<KEY>/` (`0700`, files `0600`, written atomically): `run.json` with the state and the scheme and agents it started with, results by step and round, logs.
- `chat::Manager`: a chat can be started with an agent's prompt, model and fixed access, remembered by chat id for resumes; the engine hears of a turn's end and its last message. `Host` is called with the chat locked, so this only queues an event.
- `analysis::agent`: its argument building and `run` become usable by other runs. The analysis itself does not change.
- `api.ts` and ts-rs as everywhere; an event `pipeline-changed`.
- `AGENTS.md` gets the new way to run `claude`, the access levels, revmux, and that an approval confirms the worktrees it lists.

## To check first while building

- That a chat of `stream-json` input keeps the `read` boundary: `dontAsk` with a whitelist, after `--resume` too, and what `AskUserQuestion` does in it.
- That `--disallowedTools "Bash(git push *)"` holds in Auto mode with the user's settings, for `git -C … push` too.
- How reliably a chat ends with the result block, and whether `--json-schema` works for chats and is better.
- That revmux works from an environment like Finder's.
- Whether a message sent in the middle of a long turn with the test plan is really taken up.

## Left to the builder

The JSON schemas in detail, prompts of the built-in agents (short; tuned on real tasks), the canvas by hand or by a library (the CSP allows nothing external), the layout of "Tidy up", names of commands and types.
