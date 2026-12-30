# Roadmap: working on a task without leaving jirmux

## Goal

A task goes from "open it on the board" to "the pull request is in Bitbucket"
inside jirmux. The code is worked on through chats with Claude Code; Rex,
a terminal and revdiff are not needed.

Before stage 1, "New session" and "Resume" started an interactive `claude` in a
Rex window, and jirmux only listed the sessions.

The flow to support:

1. Open a task, start a session.
2. Discuss it with the agent: extra analysis, open questions.
3. The agent develops with the user's own skills, memory and MCP servers.
4. Checks, simplify, revmux.
5. Look through the code.
6. Push to Bitbucket, open the pull request.

## Approach

jirmux runs `claude` as a background process that speaks `stream-json` both ways
and draws the conversation itself.

- Not an embedded terminal: cheaper, but it is Rex inside jirmux, not a chat.
- Not a chat with a terminal next to it: two interfaces to maintain, and review
  comments would not reach the chat.

Everything stage 1 needs from the protocol was tried by hand, see
[Findings](#findings).

Principles:

- A chat is an ordinary Claude Code session: same id, same transcript in
  `~/.claude/projects`, still openable with `claude --resume`.
- Chats use the user's normal Claude Code settings. The task analysis keeps its
  own read-only sandbox; the two launch paths do not share permissions.
- Each stage is useful by itself and gets its own design doc before any code.

The sketches below show content and behaviour, not the final look.

## What is next

The order was agreed on 2026-12-30, after a comparison with [CM](https://cm.bobuk.io).
The direction: today the graph of the steps is one of roles, the same for every ordinary
task; what is missing is a graph of the work, made for each task.

1. Real tasks through the factory, an ordinary one and an analytics one: what breaks and
   what a task costs is not known yet
2. Done on 2026-12-30: steps that run a command (stage 5, part 5b), a check that no model
   has to judge, which each part of a large task will need too
3. Done on 2026-12-30: a large task in parts (stage 6, part 3)
4. The project memory (stage 6, part 4)
5. A foreman (stage 6, part 5), once real failures have shown what it has to deal with

Manual QA (part 5b) was done on 2026-12-30 beside these. Put off: the editor (part 5c),
Today, the team lead and Tilt.

## Stage 1: Chat

A task can be discussed and developed in a chat inside jirmux.

```
┌ ← Board   ALFAIAAS-123                                ↗ Jira ┐
│ Description │ + New chat        │ Fix quota check  ● Needs you│
│ Analysis    │ ● Fix quota check │ You     Yes, fix it         │
│ Chats 3     │   just now        │ Claude  The check now…      │
│             │   Open questions  │  ▸ 3 actions · 1 file +12 −3│
│             │   yesterday       │  ┌ Claude wants to run ───┐ │
│             │                   │  │ make generate          │ │
│             │                   │  │ [Allow]  [Deny]        │ │
│             │                   │  └────────────────────────┘ │
│             │ ───────────────── │ ┌─────────────────────────┐ │
│             │ ▸ 3 repositories  │ │ Message…                │ │
│             │                   │ │ Auto ▾    [Stop] [Send] │ │
└─────────────┴───────────────────┴─┴─────────────────────────┴─┘
```

The stage ships in two parts, each with its own design doc, review and merge.

### Part 1a: a working chat (done)

- [x] The Sessions tab becomes Chats: one list of the task's chats, not grouped
      by repository, next to the open chat
- [x] "New chat" starts at once, without picking a repository; a task's
      repositories are added separately, with the worktree confirmation as today
- [x] Earlier sessions, including those started in Rex, open as chats with their
      history
- [x] The answer streams in; Markdown and code blocks are rendered
- [x] Agent actions are collapsed into a group with a summary line; a click shows
      the actions, another one the output
- [x] Permission requests: allow, deny
- [x] Questions with options, including several answers and a custom one
- [x] Plans: approve, or send back with a comment
- [x] Permission mode switch: Manual, Accept edits, Plan, Auto; Auto by default;
      deny rules from the user's settings still apply
- [x] Stop interrupts the turn
- [x] The agent keeps working when the user goes to the board or another task
- [x] Quitting while an agent works asks for confirmation; an interrupted chat
      can be continued. Known gap: after a
      crash a mode picked during a turn may be lost. A command left running
      in the background whose shell has exited (`cmd &`) outlives the chat
- [x] A chat that is still open elsewhere (Rex) is marked as such; continuing it
      asks for confirmation first
- [x] Clear errors: `claude` not found, not logged in, usage limit, process died
- [x] "Open in Rex" on every chat (removed in stage 4)

### Part 1b: comfort (done)

- [x] Delete a chat from its menu (right click in the list): jirmux hides it,
      Claude Code keeps the transcript
- [x] A click on an edit shows its diff
- [x] "Allow in this chat" in permission requests: the rules Claude Code
      suggests, shown under the buttons. They stay with the chat, also after a
      restart of jirmux
- [x] Messages sent while the agent works: Claude reads them after its current
      step; until then they can be edited or removed. After Stop, Deny or a dead
      process they stay as "Not sent"
- [x] Slash commands and skills with completion after `/`. Known gap: the
      prompts of MCP servers are not offered
- [x] Voice typing: hold Space in the composer, or click the microphone; the
      text can be corrected and is never sent by itself. Known gap: names
      from the code (`useKept`) are recognised as words

Small fixes left from the review of part 1a:

- [x] Leaving a chat while Send is in flight and coming back keeps the sent
      text in the composer: the draft is cleared only by the composer that sent it
- [x] Ending a process a second time returns once `claude` exits, before the
      groups of its commands are killed
- [x] Quit from the Dock's menu asks too (`applicationShouldTerminate:`), and so
      does logging out

Left from the review of the message queue:

- [x] One way to send again what did not reach Claude: every such message goes
      back to "Not sent", also when several were read together. An error is
      only dismissed
- [x] The Jira tests failed now and then: with `http_proxy` set, requests to the
      local mock server went through the proxy, which dropped some
- [x] The chat tests failed now and then when many ran at once: macOS checks
      every new executable when it first runs, one at a time and for about
      0.3 s, and each test wrote its own `claude`

Left from the review of "Allow in this chat":

- [x] Only suggested rules that can be shown under the buttons are sent with the
      answer

### Decisions

- A new chat gets the task analysis and the repositories it suggests as context,
  and the shared auto memory of the repository root.
- The UI says "chat", not "session". A chat belongs to the task, not to a
  repository.
- Look: variant B of the mockups (2026-12-21): the chat list on the left, the
  chat on the right, requests inside the feed.
- Questions and plans are in 1a: without them an agent that uses the user's
  skills soon gets stuck.
- An edit's diff is Claude Code's `structuredPatch` from the tool result, with
  line numbers; until the result arrives (a pending permission) it is built
  from the call's arguments, without them. A failed or denied edit shows its
  output instead.
- The commands offered after `/` come from the short `claude -p` that tells the
  models, not from the chat's process: there is none before the first message.
  Typing `/` asks for them again, so a skill just written is offered at once.
  A picked command is put into the message, not sent: it may take arguments.
- "Allow in this chat" (Claude Code's "for this session") applies only the
  suggested `addRules` that allow, always with the destination `session`: no
  settings file is written, and a suggestion to switch the mode is dropped.
  jirmux keeps them for the chat and gives them to its next process in
  `--settings`. Without suggested
  rules (an edit suggests only a mode) the button is not shown.
- Messages sent during a turn go to Claude Code's own queue, with its default
  priority: Claude reads them in the same turn, so it can be corrected on the
  go. A queue in jirmux, or the priority `later`, would hold them until the turn
  ends. jirmux keeps a copy, because the queue dies with the process. "Not sent"
  messages live in memory only; quitting asks first.
- Voice typing is Whisper (`large-v3`) on this machine. macOS dictation knows
  Russian but not English terms in it ("pull request в Bitbucket" became "Pull
  Quest в питбайк"), and Claude Code's `/voice` is not offered outside its
  terminal. `whisper-cli` is a program of its own: a crash in it cannot take the
  chats down, and its 2.2 GB of memory are free after each answer.
- The backend owns the `claude` processes and the state of each chat; the UI
  attaches to a running chat. The tab and the task page unmount when
  left, so nothing about a running chat may live only there. This also prepares
  the parallel chats of stage 2.
- The backend builds the chat feed: the transcript and the live stream are parsed
  into the same items (message, action, request); the UI gets a snapshot and
  updates.
- Opening a chat only reads its history; `claude` starts with the first message.
- Escape in a chat closes a menu or moves the focus back to the chat list. It never stops
  the agent (only Stop does) and does not jump to the board.

Done when (both parts): a task can be taken from discussion to reviewed commits
without opening Rex, apart from viewing the whole diff and pushing.

## Stage 2: Several chats at once

It is always clear which task needs attention.

```
┌ In progress ───────────────┐
│ ALFAIAAS-123               │
│ Fix quota check            │
│ ● needs you: permission    │
├────────────────────────────┤
│ ALFAIAAS-130               │
│ Delete stale volumes       │
│ ◐ working · running tests  │
└────────────────────────────┘
```

- [x] Several chats run in parallel, in one task and across tasks
- [x] Chat states: working, needs you (permission, question, plan), finished,
      failed. Finished and failed stay on the board until the chat is opened
- [x] The state is shown on the board card, in the Chats tab and in the chat
- [x] macOS notifications for "needs you", "finished" and "failed"; a click opens
      the chat
- [x] Quick switching between active chats: `Chats ▾` in every header, Cmd+J
- [x] An app update does not restart jirmux while an agent works: it asks first
- [x] Idle `claude` processes are stopped after 15 minutes and started again on
      the next message
- [x] The end of a turn is told also after an agent's request was denied in it,
      and the waiting messages stay in the queue
- [x] `%` in a chat's title is shown in the notification: sent as `%%`, as Apple
      documents
- [x] A click on a notification after jirmux has quit opens the chat, not only
      jirmux

Done when: two tasks can be developed side by side without checking each one by
hand.

### Decisions

- An idle process is one of a finished turn with nothing waiting, nothing running
  in the background and no schedule: all of these would end with it. The chat on
  screen keeps its process too.

## Stage 3: Diff

The code is reviewed in jirmux; revdiff is not needed.

```
┌ Description │ api-gateway ▾   Whole branch ▾     3 files  +48 −9 ┐
│ Analysis    │ ┌──────────────┬───────────────────────────────────┐ │
│ Chats 2     │ │ handler.go   │ 41    if q == nil {               │ │
│ Diff        │ │ quota.go     │ 41  + if q == nil || q.Limit == 0 │ │
│             │ │ quota_test.go│     ┌───────────────────────────┐ │ │
│             │ │              │     │ Why is 0 not "unlimited"? │ │ │
│             │ │              │     └───────────────────────────┘ │ │
│             │ └──────────────┴───────────────────────────────────┘ │
│             │ 2 comments                        [Send to chat ▾]   │
└─────────────┴──────────────────────────────────────────────────────┘
```

The stage ships in two parts.

### Part 3a: looking through (done)

- [x] A Diff tab in the task, per repository
- [x] What to compare: the whole branch against its base, uncommitted changes,
      a single commit; the base is found automatically and can be changed
- [x] File list, syntax highlighting, unified and side-by-side views
- [x] New, deleted, renamed, binary and very large files are handled
- [x] The diff refreshes as the agent edits

### Part 3b: review (done)

- [x] Comments on lines and ranges; they are collected and sent to a chat as one
      message with file and line references
- [x] Unsent comments are not lost when the diff refreshes
- [x] Files can be marked as viewed; a changed file loses the mark
- [x] A link from an edit in the chat to the file in the diff

### Decisions

- Looks and works like revdiff: one file on screen, shown whole, with jumps
  between hunks; changed words are brighter.
- The diff starts at the merge base with the local or the `origin` base branch,
  whichever is closer to HEAD: after a merge of a fresh `origin/master` a local
  `master` left behind would bring other people's changes in.
- Comments leave the diff once they are sent: the chat has them, and closing
  each one by hand would be work for nothing.
- A comment is found again by the exact text of its lines, never by a guess;
  when they are gone it says so and shows the old text.

Done when: a branch can be reviewed and its comments fixed without revdiff.

## Stage 4: Push, pull request, no Rex

The last steps happen in jirmux, and Rex is no longer a requirement.

```
┌ network-api ─────────────────────────────────────────────┐
│ ALFAIAAS-123 → origin/feature/ALFAIAAS-123  ✓ pushed     │
│ │ branch → test                         #41 ↗  ✓ in test │
│ │ test → master   7 commits, 3 of them from this branch  │
│ │                                 [Create pull request]│
└──────────────────────────────────────────────────────────┘
```

The stage ships in two parts.

### Part 4a: push and pull requests (done)

- [x] A Pull requests tab: every branch of the task in every repository, with
      commits to push, uncommitted files and its way to the default branch
- [x] The way is found from the history: branch → `test` → `master`, a branch for
      each of them, or straight to `master`; the first target can be changed
- [x] Push only by the user's click, never by the agent; never a force push
- [x] Push errors are readable: SSH key not loaded, VPN, rejected by the remote
- [x] Pull requests are read and created through Bitbucket's REST API, with a token
      of jirmux's own; a form with a suggested title, the commits and the default
      reviewers (at first a chat was asked to do it through an MCP server)
- [x] Refresh fetches `origin`, only by a click

### Part 4b: no Rex (done)

- [x] Remove the Rex launch code, "Open in Rex" and the Rex requirement from the
      README

### Decisions

- An own tab, not a strip in the Diff tab: a task has several repositories,
  several branches in one of them, and several pull requests for a branch.
- Whether a branch is merged is asked of git. Bitbucket tells the open pull
  requests and the merges git cannot see (squashes).
- Push and fetch stay with git: Bitbucket's API cannot take commits.

Done when: a task gets from the board to a pull request with Rex not installed.

## Stage 5: The agent pipeline

Agents with roles take a task from its analysis to a reviewed branch; the user
decides at a few points. Today the user leads one chat through design, code, tests
and review by hand.

```
analysis → solution → approval ─┬→ unit test plan ┄(while it works)┄► code
           Architect  the user  ├→ code and tests ─┬→ check the plan ─┬→ fix loop → ready
                                │  Implementer     │  Unit QA         │  3 rounds
                                │                  └→ review (revmux) ┘
                                └→ stand test plan ─────────────────────────────► ready
                                   Manual QA
```

The design and the mockups were approved on 2026-12-23; of these only the design is in git:
`docs/superpowers/specs/2026-12-23-agent-pipeline-design.md`, the plan of part 5a
`docs/superpowers/plans/2026-12-23-agent-pipeline-part1.md` and the mockups in
`.superpowers/brainstorm/`, all in the worktree `agent-factory`. Copy them out before
that worktree is removed.

### Part 5a: architect, approval, implementer (done, a real task is to be tried)

- [x] After a successful analysis the Architect starts by itself and proposes a
      short solution; nothing goes on until the user approves it
- [x] Approve, send back with a comment, or discuss in the Architect's chat; the
      approval also confirms the worktrees the solution needs
- [x] The Implementer writes the code in an ordinary chat of the task
- [x] A Pipeline tab in the task with the live diagram; the state on the board's
      cards, in `Chats ▾` and in notifications
- [x] Settings → Agents: prompt, model, access, skills and MCP servers of each;
      Settings → Pipeline: start by itself, limits
- [x] A restart of jirmux loses no finished step

Known gaps:

- `git -C <repo> commit` is refused when its message has a word such as "push",
  "fetch", "pull" or "worktree": the deny rules cannot tell it from the command. The
  agent is told to change into the repository and commit there
- The bans of Edit access guard against mistakes, not against an agent that looks for
  a way round
- A step waits for the commands and subagents its agent has left in the background,
  but a result given while they still run is accepted: "Ready" may come early. A
  question asked beside a command that never ends, such as a server, is told after 10
  minutes of silence
- What a step that is done or asks something still runs in the background has no Stop
  button: deleting the chat, closing the pipeline or quitting jirmux ends it
- An agent's chat whose `claude` never got to write a transcript shows "The chat was
  deleted" after a restart; Try again starts a new one
- An MCP server an agent names and the user does not have is left out in silence
- A scheme written by hand: one solution and one approval at most; an agent that only
  reads after the approval is not told of a solution approved later; steps without
  `pos` are drawn on top of each other
- The usage limit `seven_day_overage_included` holds back all tasks, though it seems to
  be of one model: its name does not say of which
- Saving an agent from the form loses the comments written by hand in its front matter
- Text in an agent's form that has not lost the focus is lost with Cmd+Q
- The agents' files and the scheme stay on this machine: nothing syncs them

### Part 5b: checks (done, a real task is to be tried)

First, what makes the engine simpler before more steps come:

- [x] Messages and turns have ids: `send` answers with the message's id and its
      turn, a turn's end carries its number and the ids each answer has read. A turn
      that ends in the moment jirmux tells its agent a new solution or analysis is
      no longer taken for the turn that read it
- [x] The rest of the older signals is gone: a good end stays good when a message
      after it is lost, as the ids tell it, and a message a dying process does not
      take is lost, not refused. A lost message of the user's own is no failure of
      the step: it waits in the chat for the user to send it again
- [x] The fields that belong to a running process have left the saved run
      (`StepRun.live`)
- [x] The backend alone tells a pipeline's standing and why a step waits
      (`PipelineView.now`), in place of the rules repeated in `src/pipeline.ts`

Then the checks:

- [x] Unit QA writes what the unit tests must check, hands it to the Implementer
      while it works, and afterwards checks every point by running the tests. What it
      finds goes back by the user's button, or by itself in the factory
- [x] Manual QA writes a plan of what to try on the stand while the code is written, and
      compares it with the code afterwards: what contradicts the solution goes back like
      a finding of the review. The design:
      `docs/superpowers/specs/2026-12-30-manual-qa-design.md`. Known gap, of Unit QA too:
      a chat still running when a repository is added may not run `git -C` there until
      its process has ended (15 idle minutes); it can read the files
- [x] revmux reviews the Implementer's commits (stage 6, part 2)
- [x] The fix loop: findings go back, three rounds at most, then the user decides
- [x] Steps that run a command, such as a linter; the built-in scheme lints the new code of
      Go repositories. The design: `docs/superpowers/specs/2026-12-30-command-steps-design.md`

### Part 5c: the editor (put off)

It edits the fixed scheme of the roles, while the graph of the parts will be made for each
task. Showing that graph in the Factory tab comes first.

- [ ] The pipeline is built on a free canvas in Settings; until then its file is
      edited by hand

### Later, each with its own design

- [ ] Tilt: Manual QA brings the stand up and checks by itself. Tilt was never set
      up on this machine; its configuration is in the repository `iaas-v2-tilt`
- [ ] The team lead: watches deadlines, priorities and the load of the agents over
      all tasks of the sprint. It needs the forecast of the Planning tab in the
      backend; now it is computed in the frontend (`planning.ts`)
- [ ] A spending cap, once the numbers of real tasks are known

### Decisions

- jirmux's code runs the steps, not a model: a prompt may skip a check or declare it
  passed. Not one coordinator chat with subagents (the same reason), not a Claude Code
  workflow (it takes no input from the user in the middle), not agent teams (they
  are experimental and do not start teammates with `-p`).
- Each role is a process of its own with its own permissions. The Architect cannot
  write; nobody pushes or writes to Jira.
- The first review round sends everything back, later ones only critical and major
  findings: by revmux's own record minor ones never run out.
- The Implementer may dispute a review finding; it does not block and is shown to
  the user. A failed test cannot be disputed.
- Uncommitted changes in a task's worktree block the approval: an agent would commit
  them as its own.

Done when: a task gets from its analysis to a reviewed branch, and the user has only
approved the solution and looked at the result.

## Stage 6: The factory

After one click a task goes from its solution to a branch that is ready for a pull
request. The user gets only what holds it, in one place.

The design and the plan of part 1 were approved on 2026-12-29; of these only the design is in git:
`docs/superpowers/specs/2026-12-29-factory-part1-design.md`,
`docs/superpowers/plans/2026-12-29-factory-part1.md` and the mockup
`factory-inbox.html` in `.superpowers/brainstorm/`, all in the worktree
`agent-factory`. Copy them out before that worktree is removed.

### Part 1: hand-over, decisions, Inbox (done, a real task is to be tried)

- [x] A solution lists its decisions; one is clear when it has a recommendation, can
      be undone and stays inside the task
- [x] To factory on a card and in the Pipeline tab; the first solution of such a task
      is accepted by rule, with new worktrees only, or waits for the user and says why
- [x] The decisions taken, by whom, and Change… also after the approval
- [x] The Inbox, the first page: one row for each task that waits for the user, with
      all that is needed to deal with it
- [x] A pipeline that is not handed over calls nobody

Tried with Sonnet (`cargo test live_factory -- --ignored`): a one-line change was ready
without a click, and a migration that deletes rows waited with its decision; both take
about 20 seconds.

### Part 2: review and the loop (done, a real task is to be tried)

The design and the plan: `docs/superpowers/specs/2026-12-29-factory-part2-design.md`,
`docs/superpowers/plans/2026-12-29-factory-part2.md`; the plan is not in git, in the worktree
`factory-part2`.

- [x] revmux reviews the commits beside Unit QA; its reviewers only read
- [x] In a task that was handed over the findings go back by themselves, three rounds
      at most; then, and when nothing gets better, the user decides
- [x] The Implementer may dispute a finding, and the user has the last word
- [x] A solution that touches stored data waits for the user whatever its decisions
      say, and so does code that has a migration nobody spoke of

Tried with Sonnet and the real revmux (`cargo test live_ -- --ignored`), three times
each: a planted bug was found, sent, fixed and reviewed again without a click, in about
90 seconds; a finding against the approved solution was disputed; a migration the
solution kept silent about stopped before the checks. On that change of a few lines the
whole review took 226k to 256k tokens, the one after the fix 52k to 67k.

Known limits:

- Stored data is told by words and file names. A migration under an unusual name that
  the solution does not mention passes both looks
- "The same place" is the same file: two bugs in one file may end the loop early, and
  one that moved to another file passes for progress
- Text in the code can mislead a reviewer. It cannot act, but what it finds reaches the
  Implementer
- After a crash of jirmux a review or a command it had started runs to its end, unheard;
  the next start begins the command again beside it

The parts below were put in a new order on 2026-12-30. The design of part 1 still has the
old one, with the foreman as part 3 and Today with the memory as part 4.

### Part 3: a large task in parts (done, a real task is to be tried)

The design: `docs/superpowers/specs/2026-12-30-task-parts-design.md`.

Before it one Implementer did the whole task, in several repositories too, and the graph
of the steps was the same for every ordinary task. The model is [CM](https://cm.bobuk.io):
one request is one ticket by default, and its Analyst splits only a large one, with a
worker for each ticket. This is what is called graph engineering since the summer of 2026:
a loop is one agent that repeats its work until it is good, a graph says how several such
loops hand work to each other.

- [x] The Architect proposes the parts of a task and which waits for which; the user sees
      them with the solution. A small task stays in one part
- [x] Parts that do not depend on each other go side by side, each with its own Implementer;
      none begins while three are at work
- [x] The rule stays: jirmux's code checks and runs the graph, a model only proposes it
- [x] A part is a repository: two agents in one worktree get in each other's way
- [x] The Factory tab shows the graph of the parts, and the tokens of the task and of each
- [x] The tests, the linter and the review look at the whole, after all parts; what they
      find goes to the part of its repository
- [x] A new solution never removes a part that has begun: it is told to take its work back

Tried with Sonnet (`cargo test live_a_task_in_parts -- --ignored`), once: two one-line
changes in two repositories, one after the other, were ready without a click in 31 seconds;
each part took about 125k tokens.

Known limits:

- A part that is reopened after a finding does not reopen those that were built on it; the
  next review sees what broke
- An Implementer is told to leave the worktrees of the other parts alone, not kept from it
- Parts that go side by side do not see each other's work until both are done

### Part 4: the project memory (not designed)

Decisions and what the reviews found are kept with each run already; the Architect of a
later task should get those that concern it. To be decided: what is worth keeping, how the
right few are found, and how a replaced decision goes out of use.

### Part 5: a foreman (not designed)

An agent for failures. It may not approve solutions. What it learns goes into the project
memory.

### Later: Today

The numbers of the factory. The tokens of a task come earlier, with part 3.

### Decisions

- The rules are code in the engine. A model that presses the buttons would make the
  prompt the boundary, and a daemon would need a rewrite of processes and chats first
- The factory ends with a branch on this Mac; push and pull request stay behind the
  user's click
- Once the approval has called the user, it is theirs until they start over

### Only the factory (done, a real task is to be tried)

The design: `docs/superpowers/specs/2026-12-29-factory-only-design.md`.

- [x] To factory is the only way a task is taken on; with the solution on screen it
      approves it too. Start and Take out of factory are gone
- [x] The UI says Factory; files, commands and the code keep "pipeline"

### Analytics tasks (done, a real task is to be tried)

The design: `docs/superpowers/specs/2026-12-29-analytics-factory-design.md`.

- [x] An analytics task has a scheme of its own, Analysis → Research → Approval → Ready:
      an Analyst brings a text for Jira, and nothing is written in any repository
- [x] Single points are discussed in its chat and keep their numbers; only the user accepts
- [x] Copy for both modes of Jira's editor. Tried in a web view of macOS, not yet in Jira

Tried with Sonnet (`cargo test live_analytics -- --ignored`): a research with three points
in 42 seconds.

## Project rules to revisit

`AGENTS.md` describes today's app. Change each rule with the stage that needs it:

- Stage 1: launching is no longer only through `rex run`; the chat is a second,
  writing way to run `claude`, separate from the read-only analysis
- Stage 3: "the branch is named exactly `<KEY>`" is not true in practice, see
  [Findings](#findings); more read-only git commands in production code (done:
  `diff`, `log`, `reflog`, `merge-base`, `ls-files`)
- Stage 4: `git push`, only on the user's click (done, `git fetch` too)
- Stage 5: a third way to run `claude`, agents with an access level each; an approved
  solution confirms the worktrees it lists (both done); revmux is run by jirmux

## Findings

Checked on 2026-12-21 with Claude Code 2.1.353 and the Haiku model, in throwaway
sessions. The protocol is not documented as stable: recheck after Claude Code
updates.

### Chat protocol

`claude -p --input-format stream-json --output-format stream-json --verbose
--permission-prompt-tool stdio`; requests in both directions are
`control_request` / `control_response`.

- One process serves many turns. A message sent during a turn is read after the
  current tool call, in the same turn; if the turn ends first, it starts the
  next one. Several waiting messages are read together. With `priority: "later"`
  they wait for the end of the turn. Slash commands always do.
  (Rechecked on 2026-12-22 with 2.1.355.)
- `command_lifecycle` events tell what happens to each message, by its uuid:
  `queued`, `started`, `completed`, `cancelled`. `cancel_async_message` takes one
  back until it is read. Both are undocumented.
- `interrupt`, and a denial with `interrupt`, start the waiting messages at once.
  `cancel_queued: true` in the `interrupt` cancels them; before a denial they are
  cancelled one by one.
- A message read in the middle of a turn is an `attachment` of the type
  `queued_command` in the transcript, with its uuid in `source_uuid`. Reports of
  agents (`isMeta`) and of background commands look the same.
- Messages still waiting when the process dies are gone, also after `--resume`.
- `interrupt` stops a running command at once; the turn ends with
  `error_during_execution`, and the same process takes the next message.
- `set_permission_mode` works between turns (`acceptEdits` and `auto` tried) and
  at once during one (`plan` tried). A mode picked for "after this turn" reaches
  Claude just after a waiting message has started the next turn.
- `set_model` and `apply_flag_settings {effortLevel}` switch the model and the
  effort between turns and write no settings file. `set_model` is answered late:
  `get_settings` sent right after it still tells the old model (2.1.355). A turn
  that a waiting message has just started is still answered by the old model.
- `get_context_usage` tells the context, during a turn only at its end;
  `rate_limit_event` brings the 5h and 7d limits with every turn. `initialize`,
  `get_settings` and `get_usage` are answered without a message.
- `AskUserQuestion` and `ExitPlanMode` arrive as permission requests
  (`can_use_tool`). Answers to questions go into `updatedInput.answers`.
- Comments on a plan must be worded as the user's words. A bare text in the
  denial was taken for a tool error and ignored. Both of these worked: the
  wording "The user doesn't want to proceed with this tool use. … the user
  said:", and a denial with `interrupt` followed by an ordinary message.
- Denying an agent's request (it has an `agent_id`), even with `interrupt`, stops
  that agent only: the turn goes on, whether the agent ran in the background or
  the turn waited for it (2.1.357).
- `background_tasks_changed` lists the commands and agents that go on in the
  background each time one starts or ends (2.1.357). The turn that started them ends
  with a `result` of its own, and Claude begins another when they are over. MCP servers run in the
  process group of `claude`; background commands lead groups of their own.
- "Allow for this session" is `updatedPermissions`. The suggested rules default
  to `localSettings`, which is a file in the worktree: send them with the
  destination `session`. Apply only the `addRules` ones: the same list also
  suggests switching the whole chat to `acceptEdits`.
- `initialize` returns the commands and skills for completion after `/`. A
  project command and `/context` ran as ordinary messages. Commands that only
  make sense in a terminal (`/color`, `/focus`) are in the list too and need
  filtering. The list is the same in the home folder and in a task's folder. A
  running process notices a new skill itself and tells it with
  `commands_changed` (2.1.355).

### Sessions open elsewhere (stage 1)

- `claude agents --json` lists live sessions with `pid`, `sessionId`, `cwd` and
  `status` (`idle`, `busy`), those in Rex included. A session leaves the list
  when its process ends. jirmux tells its own processes apart by pid.
- A session started in a terminal resumes in the background with its context.
- Claude Code does not object when the session is still open in the terminal, so
  the warning has to come from jirmux.

### A chat for the whole task (stage 1)

`claude` starts in `~/.jirmux/worktrees/<KEY>`, the folder that holds the
worktrees. Tried with throwaway repositories:

- A repository added while the chat runs can be read at once.
- Auto memory follows the start folder, so each task would start with an empty
  one. `--settings '{"autoMemoryDirectory": "…"}'` points it to a chosen folder.
- `CLAUDE.md` of a repository in a subfolder was not loaded, although the docs
  say it is. With a note in `--append-system-prompt` to read `CLAUDE.md` and
  `AGENTS.md` before working in a repository, the agent read it.
- By the docs, `.claude/settings.json` (permissions, hooks) is read only from the
  start folder. No current worktree has one, or an `.mcp.json`.

- The system prompt is recorded once per conversation: another
  `--append-system-prompt` on `--resume` is ignored unless
  `--system-prompt-snapshot off` is passed.

### Agents with fixed permissions (stage 5)

Tried on 2026-12-23 with 2.1.357, Haiku and Sonnet, in a throwaway repository with a
local remote.

- A `stream-json` chat with `--permission-mode dontAsk`, a whitelist and no user
  settings refuses what is not listed, after `--resume` too, without asking jirmux.
- `AskUserQuestion` is refused in it as well: the Architect asks in its text.
- `--disallowedTools` holds in Auto mode with the user's settings. `Bash(git push*)`
  with `Bash(git -C * push*)` stopped `git push`, `cd repo && git push`,
  `git -C repo push` and `git -C repo --no-pager push`.
- Haiku ended its answers with the fenced block it was asked for, after a resume too;
  only a few were tried.
- `--json-schema` works in a chat, but makes every turn end with an object, a mere
  answer to a question too.
- The whole way was tried with Sonnet by a test, `cargo test live_ -- --ignored`: the
  Architect's `touch` was refused by `dontAsk`, the Implementer committed and its `git
  push` was refused by the rule in Auto mode; it takes about 30 seconds.
- `Agent(isolation:worktree)` among the denied tools refuses an agent with a worktree of
  its own; without the rule one was made.
- A stop between a turn and the one a waiting message starts ends that next turn: the
  message is in the feed, the step says it was stopped, and Try again goes on.
- Transcripts have records (`api-request-blob`) that repeat what was sent to the API:
  only `user` and `assistant` ones, and attachments, are the conversation.
- `usage` in a `result` is of that turn; `total_cost_usd` is of the whole process.

### Hooks (stage 1)

- The user's hooks, skills and plugins load in a background process; every hook
  that ran exited with 0.
- The Rex and agterm hooks do nothing outside their terminal. jirmux must remove
  `REX_*`, `AGTERM_*` and `CLAUDE*` session variables from the environment of a
  chat, or a jirmux started from a terminal would report to that terminal.

### Base branch (stage 3)

- The first reflog entry of the branch names it ("Created from origin/test") and
  survives renaming the branch. It was there in all 9 current worktrees.
- Order: reflog, then origin's HEAD, then `master` or `main`; the diff starts at
  the merge base. The user can pick another base.
- 6 of the 9 worktrees are not on a branch named `<KEY>`: they are on
  `feature/<KEY>` or `feature/<KEY>-master`. A task can also hold two worktrees
  of one repository with different bases. Stages 3 and 4 must read the actual
  branch and never derive it from the task key or the folder name.

### Push from the app (stage 4)

- The remotes use SSH. The key is in the system `ssh-agent`, whose socket apps
  started from Finder get too, so no credentials need to be stored.
- The key's file name is not a default one and `~/.ssh/config` does not mention
  the corporate host. If the agent loses the key, push fails until it is added
  again; jirmux must say so instead of hanging on a prompt (`BatchMode=yes`,
  `GIT_TERMINAL_PROMPT=0`).

## Not planned

- An embedded terminal
- Editing code by hand in jirmux
- Writing to Jira
- Attachments and images in the chat
