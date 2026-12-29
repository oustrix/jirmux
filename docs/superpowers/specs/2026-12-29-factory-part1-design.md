# The factory, part 1: hand-over, decisions, Inbox

**Why:** today the user leads every task through its pipeline and jirmux helps. The user wants the approach of [CM](https://cm.bobuk.io): work goes on by itself, and the user only gets what holds it. The source of work is the corporate Jira, not requests written in the app.

**When it works:** after one click on a card a task goes from its solution to a branch that is ready for a pull request. The user is asked only about decisions that are really theirs, and finds everything that waits for them in one place.

**A failure would be:** code written for a task the user never handed over; a decision taken silently that cannot be undone; work that stands without a row in the Inbox; an Inbox full of rows that hold nothing.

## The whole and its parts

Agreed order; each part gets its own design:

1. **This one:** "To factory", decisions taken by rule, the Inbox.
2. Code review before the branch is ready, and a loop that sends findings back by itself, three rounds at most.
3. A foreman agent for failures. It may not approve solutions.
4. Today (numbers) and the project memory.

**Not goals of part 1:** sending test findings back by itself, a foreman, metrics, project memory, a daemon, a phone client, other agents than Claude Code, writing to Jira, a push or a pull request without the user's click, more parallel work than the settings allow.

## Approaches

How the factory is built (the user picked the first):

- **Autonomy inside the engine.** jirmux's code presses the buttons by fixed rules. Predictable and testable, keeps what is there. Unusual failures come to the user, and jirmux has to be running.
- A foreman model that presses the buttons. It would handle more, but the prompt would hold the safety boundary, against the roadmap's decision that code runs the steps.
- A daemon with the app as its client, as in CM. Works with the app closed, but costs a rewrite of processes and chats before it brings anything.

Decided by the user as well:

- The factory ends with a **branch that is ready on this Mac**. Push and pull request stay behind the user's click (CM's `delivery pr` is the same).
- A solution is accepted by rule **only for tasks the user has handed over**. In CM the user writes or takes each request themselves; in Jira anybody writes the task, so the click stands for that.
- The Inbox is **a list with details beside it**, not a list with rows that unfold.

Points marked (call) below were settled by the designer.

## Hand-over

- A card on the board gets **To factory** while the task has an analysis, is not done in Jira and has no approved solution. No confirmation. If the task has no pipeline yet, the click starts it, as Start does.
- The run keeps that it was handed over, when, and the time of the analysis it was handed over with. It survives a restart. Runs saved before this change are not handed over.
- Analysis and solution are still prepared for all tasks of the sprint, as now, by the same settings.
- The Pipeline tab has the same button, and **Take out of factory** while the solution is not approved. Taking out changes nothing else (call).
- Approving by hand on the Pipeline tab works as before, for any task.
- To factory on a paused pipeline also continues it. (call)
- **Start over** keeps the hand-over and takes the time of the analysis there is now: the user has just looked at the task and clicked. (call)
- A solution made before this change does not list its decisions, and the chat of its Architect does not know the format. At the hand-over jirmux asks that Architect once to give the block again with the decisions, and explains the field; then the rule applies. If that fails, the step needs the user, like any answer that cannot be read. (call)
- A hand-over is refused, with the reason shown, where a pipeline cannot be started today, and when its scheme has no solution or no approval step.

## Decisions

The Architect's block gets `decisions`, each with:

| Field | Meaning |
|---|---|
| `question` | What is to be decided |
| `options` | At least two, in words |
| `recommended` | Which of them, or none |
| `reversible` | It can be undone later without loss |
| `in_scope` | It keeps to what the task asks |
| `why` | One line: why this option, or why it is the user's |

- jirmux numbers them, as the points of a test plan. A block without the field, with fewer than two options or with a recommendation that is not among them is sent back like any bad block. An empty list is allowed. A flag that is left out counts as "no".
- `questions` stays for what cannot be put as a choice.
- The format is told in the text jirmux adds to every prompt, not in the Architect's own prompt, which the user may have changed. The Architect is told to list the choices a reviewer would ask about, not every detail, and not to repeat the chosen option in the solution's text.
- A decision is **clear** when it has a recommendation, is reversible and in scope. Any other is **the user's**.

### When jirmux accepts a solution by itself

All of these, checked by code:

1. The task is handed over, its pipeline is not paused, and the task is not done in Jira.
2. The solution lists its decisions, all of them clear, and has no open questions.
3. The task was not analysed again since the hand-over: the user looked at an older text. (call)
4. Every repository of the solution is one the analysis has picked.
5. Each of them gets a new worktree on a new branch from the default branch that was found. A worktree or a branch that is already there may hold the user's own work, so it is shown to them, even without uncommitted changes. (call)

Then jirmux takes the recommended options, makes the worktrees and lets the work begin, by the same path as the user's approval: a solution or a plan of worktrees that has changed meanwhile is not approved. Nothing is notified.

If a condition fails, or a worktree cannot be made, the approval waits for the user and says which condition it was. While jirmux checks, the approval does not call the user. A restart in the middle checks again; worktrees made before it are then found as there, so the user is asked (rule 5).

**Once the approval has called the user, it is theirs** (call): jirmux does not accept that solution later, nor another one the Architect proposes after "Send back…" or a talk, even when all is clear by then. Only Start over, or taking the task out and handing it over again, lets the rule decide anew. A talk before the first solution, such as the answer to the Architect's question, does not count. A pause is no failed condition: the check waits for Continue.

The rule is for the first approval only. A later solution, offered after the approval, always waits for the user, as now.

### Taken and changed decisions

- With the approved solution the run keeps, for each decision, the option taken and by whom: the rule or the user. The agents that get the solution get these too, and are told that they win over its text.
- The Pipeline tab lists the decisions: question, option, "Taken: recommended, can be undone" or "Yours: cannot be undone" (outside the task, no recommendation).
- **Change…** on a taken decision picks another of its options. After the approval this is a new solution for the agents, with everything that follows from one today: the Implementer is told in the middle of its work or works again, the test plan is made anew, a ready pipeline is not ready any more. The code of the old option is not reverted by jirmux; the Implementer changes it.
- The Architect is not told of a change by itself. When it offers a later solution, the user's own choices are carried over where question and option are the same, and the card names those that found no place; choices of the rule are not carried over. While an offer waits, Change… is off: first approve or drop the offer. (call)
- What no option covers goes through "Send back…" before the approval and through the Architect's chat after it, as now.

## Inbox

The first page of the strip: Inbox, Board, Planning. jirmux opens on it. (call) A task opened from it returns to it.

### What is in it

One row for a task, the most urgent thing first; the details show all that waits in it. The backend decides what is in it, not the UI.

| Row | From |
|---|---|
| Decisions that are the user's, or another reason the rule did not hold | the approval of a handed-over task |
| A question, a repository asked for, test findings, a failure, an interruption by a restart, a new solution offered | any pipeline that is handed over or approved |
| "Paused: the task left the board", with Continue | the same, when jirmux paused it and not the user, unless the task is done |
| A permission or a question in a chat, a failed chat | any chat, but not of an agent whose pipeline is neither handed over nor approved |
| Ready for a pull request | a pipeline that has ended |

- **Not in it:** a pipeline that was neither handed over nor approved. It holds no work, and with automatic starts there is one for each task of the sprint. Its card says "Solution ready · 4 decisions, all clear" or "… 1 is yours". If its Architect asks or has failed, the card says that. For the same reason it no longer notifies; `Chats ▾` lists it but does not count it as waiting. (call)
- Not in it either: what stands only because the user paused or stopped it (a question or findings that a paused pipeline still came to are in it), what waits for a usage limit, the paused pipeline of a task that is done, a chat that has merely finished (it stays in `Chats ▾`). (call)
- Order: what holds work before what is ready; within both, by Jira priority, then the longest waiting first. (call)
- The number on the tab counts what holds work, not what is ready. (call)
- Under the list: "3 at work, 2 in the queue". An empty Inbox says "Nothing needs you" and the same line.
- A ready row stays until the user presses **Remove from Inbox** or the task is done in Jira. Looking at it in the Inbox does not remove it, and neither does opening the task. Pipelines that were ready and looked at before the update do not come back. (call)

### The details

They are the panel the Pipeline tab shows for that step, without the diagram, so that both places have the same buttons and rules:

- **Decisions:** first the user's, with the options, the recommended one chosen; without a recommendation nothing is chosen and the button waits. Then the reason if it was another one, "Taken without you", the worktrees, and the whole solution: the user sees all that the Implementer will be sent. Buttons: **Decide and start**, **Send back…**, **Open task**.
- **Question, permission, failed chat:** the chat itself, as in the Chats tab, with its message field. Seen there counts as watched.
- **Repository, findings, failure, interruption, offered solution:** as in the Pipeline tab today.
- **Ready:** the summary, **Diff**, **Pull requests**, **Remove from Inbox**.

When a row is dealt with, the next one is shown. A row that goes by itself never takes a half-written text with it: drafts are kept as elsewhere in jirmux, and the shown item does not change while the user types. (call)

Clicking a notification opens the task, as now.

## The card

| State | Foot of the card |
|---|---|
| Solution ready, not handed over | button To factory, "4 decisions, all clear" |
| Analysed, no solution yet | button To factory |
| Not handed over, the Architect asks or failed | button To factory, "Architect asks" or "Architect failed" |
| Handed over, at work | "Factory · Implementer" |
| Handed over, waits | "Factory · 1 decision is yours", or what else it is |
| Ended | "Ready for a pull request" |

Clicking elsewhere on the card opens the task. The mockup is `.superpowers/brainstorm/3006-1798504424/content/factory-inbox.html`, variant B; its look is a guide, the app's own styles win.

## What stays true

- Jira is only read. Agents may not push. No worktree or branch is overwritten.
- Before a hand-over or an approval agents only read. AGENTS.md says today that a worktree is made only after the user confirms it and that a step that changes files comes after an approval; both have to say that a hand-over, with the rule above, is such a confirmation.
- The limits of Settings → Pipeline (tasks and Architects at once) hold for the factory too.
- UI texts are in English. README, AGENTS.md and the roadmap are brought up to date.

## Left to the builder

Names of types, events and commands; where the check of the rule runs, as long as slow git does not hold up other pipelines; how the panel of the Pipeline tab is shared; the split into commits; tests in the style of those there, with the rule, the hand-over across a restart and "nothing waits without a row" covered.

## Known limits

- The Architect itself says what is reversible and in scope, and the text of a task could talk it into "all clear". The user's click, rules 3 to 5, and an end on a local branch bound the damage; the Implementer still runs with the user's rights and without a sandbox.
- A new branch starts from the local default branch, which may be behind `origin`: jirmux fetches only on the user's click.
- jirmux has to be running; a quit interrupts the work, and an interrupted Implementer waits for Continue.
