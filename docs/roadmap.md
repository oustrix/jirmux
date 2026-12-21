# Roadmap: working on a task without leaving jirmux

## Goal

A task goes from "open it on the board" to "the pull request is in Bitbucket"
inside jirmux. The code is worked on through chats with Claude Code; Rex,
a terminal and revdiff are not needed.

Today "New session" and "Resume" start an interactive `claude` in a Rex window,
and jirmux only lists the sessions.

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
- "Open in Rex" stays as a fallback until stage 4.

The sketches below show content and behaviour, not the final look.

## Stage 1: Chat

A task can be discussed and developed in a chat inside jirmux.

```
┌ ← Board   ALFAIAAS-123   ↗ Jira ─────────────────────────────┐
│ Description │ ‹ Sessions   api-gateway · Fix quota check     │
│ Analysis    │                                                │
│ Sessions 2  │  You    Close the open questions first         │
│             │                                                │
│             │  Claude Two are left. The first one is…        │
│             │    ▸ Read quota.go                             │
│             │    ▾ Edited handler.go  +12 −3                 │
│             │        - if q == nil {                         │
│             │        + if q == nil || q.Limit == 0 {         │
│             │    ▸ Ran go test ./…                           │
│             │                                                │
│             │  ┌ Claude wants to run: make generate ───────┐ │
│             │  │ [Allow]  [Allow for this session]  [Deny] │ │
│             │  └───────────────────────────────────────────┘ │
│             │ ┌────────────────────────────────────────────┐ │
│             │ │ Message…                                   │ │
│             │ └────────────────────────────────────────────┘ │
│             │  Mode: Auto ▾                  [Stop]  [Send]  │
└─────────────┴────────────────────────────────────────────────┘
```

- [ ] "New session" and "Resume" open a chat in the task; picking a repository
      and confirming the worktree stay as they are
- [ ] Earlier sessions, including those started in Rex, open with their history
- [ ] The answer streams in; Markdown and code blocks are rendered
- [ ] Agent actions are collapsed to one line; a click shows the output, or the
      diff of that edit
- [ ] Permission requests: allow, allow for this session, deny
- [ ] Questions with options, including several answers and a custom one
- [ ] Plans: approve, or send back with a comment
- [ ] Permission mode switch: Manual, Accept edits, Plan, Auto; Auto by default;
      deny rules from the user's settings still apply
- [ ] Messages sent while the agent works are queued; Stop interrupts the turn
- [ ] Slash commands and skills with completion after `/`
- [ ] The agent keeps working when the user goes to the board or another task
- [ ] Quitting while an agent works asks for confirmation; an interrupted chat
      can be continued
- [ ] A session that is still open elsewhere (Rex) is marked as such; continuing it
      asks for confirmation first
- [ ] Clear errors: `claude` not found, not logged in, usage limit, process died
- [ ] "Open in Rex" on every session

Done when: a task can be taken from discussion to reviewed commits without
opening Rex, apart from viewing the whole diff and pushing.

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

- [ ] Several chats run in parallel, in one task and across tasks
- [ ] Chat states: working, needs you (permission, question, plan), finished,
      failed
- [ ] The state is shown on the board card, in the Sessions tab and in the chat
- [ ] macOS notifications for "needs you" and "finished"; a click opens the chat
- [ ] Quick switching between active chats
- [ ] An app update does not restart jirmux while an agent works
- [ ] Idle `claude` processes are stopped and started again on the next message

Done when: two tasks can be developed side by side without checking each one by
hand.

## Stage 3: Diff

The code is reviewed in jirmux; revdiff is not needed.

```
┌ Description │ api-gateway ▾   Whole branch ▾     3 files  +48 −9 ┐
│ Analysis    │ ┌──────────────┬───────────────────────────────────┐ │
│ Sessions 2  │ │ handler.go   │ 41    if q == nil {               │ │
│ Diff        │ │ quota.go     │ 41  + if q == nil || q.Limit == 0 │ │
│             │ │ quota_test.go│     ┌───────────────────────────┐ │ │
│             │ │              │     │ Why is 0 not "unlimited"? │ │ │
│             │ │              │     └───────────────────────────┘ │ │
│             │ └──────────────┴───────────────────────────────────┘ │
│             │ 2 comments                        [Send to chat ▾]   │
└─────────────┴──────────────────────────────────────────────────────┘
```

- [ ] A Diff tab in the task, per repository
- [ ] What to compare: the whole branch against its base, uncommitted changes,
      a single commit; the base is found automatically and can be changed
- [ ] File list, syntax highlighting, unified and side-by-side views
- [ ] New, deleted, renamed, binary and very large files are handled
- [ ] Comments on lines and ranges; they are collected and sent to a chat as one
      message with file and line references
- [ ] The diff refreshes as the agent edits; unsent comments are not lost
- [ ] Files can be marked as viewed; a changed file loses the mark
- [ ] A link from an edit in the chat to the file in the diff

Done when: a branch can be reviewed and its comments fixed without revdiff.

## Stage 4: Push, pull request, no Rex

The last steps happen in jirmux, and Rex is no longer a requirement.

```
┌ api-gateway · ALFAIAAS-123 ──────────────────────────────┐
│ 4 commits to push · working tree clean                   │
│ [Push]   [Ask the agent to open a pull request]          │
└──────────────────────────────────────────────────────────┘
```

- [ ] Branch state per repository: commits to push, uncommitted changes
- [ ] Push only by the user's click, never by the agent; never a force push
- [ ] Push errors are readable: SSH key not loaded, VPN, rejected by the remote
- [ ] The agent opens the pull request through the Bitbucket MCP server; its link
      is shown in the task
- [ ] Remove the Rex launch code, "Open in Rex" and the Rex requirement from the
      README

Done when: a task gets from the board to a pull request with Rex not installed.

## Project rules to revisit

`AGENTS.md` describes today's app. Change each rule with the stage that needs it:

- Stage 1: launching is no longer only through `rex run`; the chat is a second,
  writing way to run `claude`, separate from the read-only analysis
- Stage 3: "the branch is named exactly `<KEY>`" is not true in practice, see
  [Findings](#findings); more read-only git commands in production code (`diff`, `log`,
  `status`, `reflog`, `merge-base`)
- Stage 4: `git push`, only on the user's click

## Findings

Checked on 2026-12-21 with Claude Code 2.1.353 and the Haiku model, in throwaway
sessions. The protocol is not documented as stable: recheck after Claude Code
updates.

### Chat protocol

`claude -p --input-format stream-json --output-format stream-json --verbose
--permission-prompt-tool stdio`; requests in both directions are
`control_request` / `control_response`.

- One process serves many turns. A message sent during a turn waits and runs as
  its own turn.
- `interrupt` stops a running command at once; the turn ends with
  `error_during_execution`, and the same process takes the next message.
- `set_permission_mode` works between turns (`acceptEdits` and `auto` tried).
- `AskUserQuestion` and `ExitPlanMode` arrive as permission requests
  (`can_use_tool`). Answers to questions go into `updatedInput.answers`.
- Comments on a plan must be worded as the user's words. A bare text in the
  denial was taken for a tool error and ignored. Both of these worked: the
  wording "The user doesn't want to proceed with this tool use. … the user
  said:", and a denial with `interrupt` followed by an ordinary message.
- "Allow for this session" is `updatedPermissions`. The suggested rules default
  to `localSettings`, which is a file in the worktree: send them with the
  destination `session`. Apply only the `addRules` ones: the same list also
  suggests switching the whole chat to `acceptEdits`.
- `initialize` returns the commands and skills for completion after `/`. A
  project command and `/context` ran as ordinary messages. Commands that only
  make sense in a terminal (`/color`, `/focus`) are in the list too and need
  filtering.

### Sessions open elsewhere (stage 1)

- `claude agents --json` lists live sessions with `pid`, `sessionId`, `cwd` and
  `status` (`idle`, `busy`), those in Rex included. A session leaves the list
  when its process ends. jirmux tells its own processes apart by pid.
- A session started in a terminal resumes in the background with its context.
- Claude Code does not object when the session is still open in the terminal, so
  the warning has to come from jirmux.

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

## Open questions

- Stage 4: a real push from an environment like Finder's was not tried, only the
  key and the agent were checked

## Not planned

- An embedded terminal
- Editing code by hand in jirmux
- Writing to Jira
- Attachments, images and voice input in the chat
