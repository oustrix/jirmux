# The factory for analytics tasks: design

The approach was chosen by the user on 2026-12-29, who left the rest to be built without further approvals.

## Intent

Tasks differ. A change task has to end in code, and the factory does that. An analytics
task has to end in the analytics itself: the user writes the result into the Jira issue
by hand. What matters on the way, in the user's words, is to be able to discuss single
points, and to search well for the connections and for what is used and how.

Today the factory has one scheme for every task. ALFAIAAS-6909, an analytics task, got a
solution for code, and an approval that would make worktrees and start the Implementer.

## Goals

- An analytics task goes `Analysis → Research → Approval → Ready`.
- Research looks wider than the analysis: callers, data, config, linked issues, pages of
  Confluence, in any repository of the root.
- Each open point can be discussed by itself, and what was agreed gets into the text.
- The result is a text that is copied and pasted into Jira.

## Non-goals

- Writing to Jira or Confluence. The user pastes the text.
- Creating the development tasks that follow. The text may propose them.
- A second agent for the search. It may come later if one does not search well enough.
- A scheme file for analytics. `pipeline.toml` stays the scheme of all other tasks.
- Another prompt for the analysis step: Research makes up for what it leaves out.

Anti-goals: a worktree, a branch or a line of code made for an analytics task; a result
accepted without the user; any change to how change tasks, bugs and other types go.

## Approaches

1. **A scheme of its own with one agent, the Analyst (chosen by the user).** The one who
   discusses has read the code. On a large task its context fills sooner.
2. Two agents, a Researcher and an Analyst. A more thorough search and a map to look at,
   but slower and dearer, and the one who discusses knows the code at second hand.
3. No factory, only the analysis and a chat. The least work, but the result is not kept,
   has to be asked for each time, and the task is not in the Inbox.

## Which tasks

The rule of the board stays: a tag `[Аналитика]` or `[Analytics]` in the summary, or the
type `Process task`. It lives in `src/taskKind.ts` today and the backend now needs it too.
It moves to the backend and the board reads it from there, so that there is one rule.

The kind picks the scheme when a run is made, and the run keeps it. A task may turn out to
have a run of the other kind that is not approved: its tag came later, or the run was made
before this change, as that of ALFAIAAS-6909. Then:

- To factory begins the run anew with the right scheme instead of handing over the old one.
- The tab says so and offers Start over. The old solution cannot be approved there, and the
  rule does not accept it either, also when the task was handed over before.
- An approved run goes on as it is.

## The scheme and the agent

- Built in: `analysis`, `research` (agent `analyst`, a new result kind `research`),
  `approval`, `ready`.
- The Analyst is a built-in agent: access Read, the code graph and Jira with Confluence,
  the Architect's model and effort. Its prompt and model can be changed in Settings like
  those of the others. It cannot be deleted while the analytics scheme uses it.
- Settings shows both schemes.
- Read stays the boundary it is. The one addition: this step's git that reads is allowed
  in every repository of the root, not only in those of the task.

What the Analyst is told to do:

- Read the analysis, then go past it: who calls this and what it calls, across
  repositories; tables, topics, protos, config and schedules that it touches; linked and
  earlier issues; the pages with the requirements.
- Name the evidence of each connection: a place in the code, an issue or a page.
- Say what was looked for and not found, and what could not be checked.
- Answer from the sources what can be answered there. Only what is left is a point.

## The result

| Part | What it is |
|---|---|
| `text` | How it works today and the connections, in Markdown |
| `points` | What to discuss: a question, what is known, the options if there are any, the recommendation, and once settled, what was agreed |
| `summary` | The text for Jira, in Markdown, complete without the rest |

All three are in the language of the task. `points` may be empty; `text` and `summary` may
not.

## Discussing

- The card shows the points, open ones first, then the text, then the summary.
- **Discuss** on a point opens the Analyst's chat with the beginning of a message about
  that point in the composer. It is not sent, and a draft that is there is kept: the new
  text goes after it.
- A turn that only talks changes nothing. When something is agreed the Analyst ends with
  the whole result again: the point settled, the text and the summary brought in line.
- A point keeps its number for the whole run, so that it means the same in the chat and on
  the card. jirmux checks it: a result that has lost an earlier point is sent back to the
  Analyst like any bad block. A point that no longer matters is settled, with the reason.
- **Send back** with a comment works as it does for a solution.

```
Analyst has finished the research            4m · 310k tokens
[Accept] [Send back…] [Discuss in chat]      2 points are open

To discuss
  1. Is the flag set for a resource or for a project?   [Discuss]
     Now each of CPU, RAM and Disk has a row of its own.
     Recommended: for a resource
  2. What happens to the quota of a finished project?   [Discuss]
  ✓ 3. Is a new API needed? No, the same one returns them

How it works now, connections
  …
For Jira                                                [Copy]
  …
```

## Accepting

- Only the user accepts; there is no rule for it, also after To factory.
- Accept is allowed with open points. The card says how many there are, and the summary
  lists them as open questions.
- It is refused when the result has changed since the user saw it, as for a solution.
- Accepting makes no worktrees and ends the run as ready.
- If a later talk in the chat brings another result, the approval opens again. Nothing was
  built on the old one, so there is no "offered" result beside an accepted one.
- For the same reason Start over is allowed after the acceptance too.

## Copy

jirmux turns the Markdown of the summary into Jira's wiki markup itself: headings, lists,
tables, code, links, emphasis. What Jira would take for markup is escaped. The clipboard
gets two forms at once: the wiki markup as plain text, for the Text mode of Jira's editor,
and HTML, for the Visual mode. Both are to be tried in the user's Jira. The agent
writes Markdown only, so the card shows exactly what is copied. Copy is there before the
approval too, and on the ready step.

## The rest of the app

- The automatic start prepares the research ahead, as it prepares solutions: until the
  user hands the task over or accepts, it calls nobody and has no row in the Inbox.
- To factory on the board or without a result on screen starts the research and counts
  the task as the user's. With the result on screen the button is Accept, which is a
  hand-over too.
- Inbox: "research to discuss" while it waits, "analytics is ready" at the end, not
  "ready for a pull request".
- The ready step shows the summary with Copy. It has no Open Diff, Open Pull requests or
  Check again.
- When the task is analysed again before the approval, the Analyst is told, like the
  Architect. After it, the tab says that the task has changed and offers Start over; asking
  the Analyst in its chat works as well.

## Constraints

- The scheme's checks hold for the new kind: one step that brings a solution or a
  research, never both; an approval comes right after it; nothing that uses worktrees may
  be in a scheme with a research.
- Runs saved by the version before load and go on unchanged.
- `AGENTS.md` and `docs/roadmap.md` are brought up to date with the change.
- UI texts in English, the code by the rules of `AGENTS.md`.

## Done when

- A task tagged `[Аналитика]` goes from To factory to a copied text, with no worktree or
  branch made, and a point settled in the chat is in that text.
- A change task goes as before: the tests of the engine there are pass unchanged.
- A live test with the real `claude` has the Analyst bring a result that can be read.

## Left to the builder

Names of events and fields, whether the approval of a research shares code with that of a
solution, the exact words of prompts and labels, the look within the present style.
