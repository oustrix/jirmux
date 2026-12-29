# The factory, part 2: review and the fix loop

**Why:** a branch is called ready today when Unit QA is content. Nobody has read the code, and every finding waits for the user's click. The user wants a handed-over task to come back reviewed, with the findings already fixed, and to be called only when the loop cannot end by itself.

**When it works:** a handed-over task reaches "Ready" only after the tests were checked and the code was reviewed on the very commits that are there. Up to three rounds of fixes happen without the user.

**A failure would be:** "Ready" after a review that did not run or was of other commits; a reviewer that changed something; a loop that burns tokens without getting anywhere; code written on after the user's say was needed; a change of stored data that nobody was asked about.

Decided by the user: revmux reviews; the reviewer only reads and approves nothing; three rounds at most; the Implementer may dispute a finding, and the user sees disputes before "Ready"; without a hand-over the user sends findings by a button. Everything marked (call) was settled by the designer.

**Not goals:** a foreman, Today, project memory, Manual QA, the scheme editor, a push or pull request without the user's click.

## Where the design of 2026-12-23 no longer fits

| It says | The code today | Here |
|---|---|---|
| Kinds `revmux`, `command`, `loop` | the scheme refuses all three | `revmux` is added; the loop is a rule of the engine, not a step |
| All checks hand their findings to the loop together | Unit QA's are sent as soon as the user clicks, which would cut a review beside it | sent once both checks have ended |
| A result holds for its commits | only for the check of the tests | for both |
| `code` answers each finding | its result has no such field | `answers` is added |
| revmux profiles `comprehensive`, then `final` | both want codex, which is not on this Mac | `claude-only` for all |
| "Read-only" reviewer | revmux starts `claude` in `auto` mode with Bash and the web | a wrapper narrows it, see below |
| The loop runs for every task | only a handed-over task goes on by itself, and it is handed over before its approval | the loop is for handed-over tasks, also when the user had to approve the solution; one never handed over keeps the button |

## Approaches

- **revmux behind a wrapper (picked by the user).** Several reviewers and a verification of each finding. Costs: a process of its own beside the chats, so stop, limit and restart are written for it; 1.3 to 6.6M tokens a round in the 23 rounds on record.
- An agent of jirmux with Read access, as a chat. Less code and cheaper, but one reader without verification.
- revmux as it is. Its reviewers could write files and use the network: against "only reads".

For the loop: a `loop` step in the scheme was the first design. A rule in the engine needs no new kind of step, and old schemes get it for Unit QA too.

## Task 1: stored data is always the user's

The model alone says today whether a decision can be undone, and a live test had it wrong for a migration.

**Before the approval.** A pure function looks for signs of a migration, or of stored data being changed or deleted, in all of a solution: text, reasons, questions, and every decision with its options. Any sign holds the approval (`Hold::StoredData`, naming the words found), whatever the decisions say.

- English and Russian, as solutions come in both. Words that are enough alone: migration, `ALTER TABLE`, `DROP`, `TRUNCATE`, `DELETE FROM`, backfill, "миграция" and the like. Words that count only near a word for data (table, column, rows, records, "таблица", "данные"): delete, remove, rename, move, convert, "удалить", "перенести".
- "No migration is needed" holds too. It asks once too often rather than once too rarely.

**After the code.** When `code` ends, and after every fix, jirmux reads what changed since each worktree's start: names of files, and changed lines. Signs: folders and names of migrations (`migrations/`, `db/migrate`, `V12__x.sql`, Alembic, Liquibase), `.sql` and schema files, and SQL or ORM calls that change a schema or delete rows. Tests and documentation do not count.

- In a handed-over task a sign stops the pipeline **before the checks**, as those run the code: `code` needs the user, with the files listed, and **Go on**, **Open Diff**, the chat. (call)
- Asked also when the user approved the solution themselves: its text may say "no migration" while the code has one, or be about another table. (call)
- **Go on** holds for the files listed; another such file asks again.
- What cannot be read is an error that needs the user, never "no signs".

## The pipeline

```
approval ─┬→ Test plan ┄┄► Code ─┬→ Check the tests ─┬→ Ready
          └→ Code                └→ Review (revmux) ─┘
                  ▲                       │
                  └── findings, 3 rounds ─┘
```

- New step kind `revmux`, built in as `review`, after `code`, beside `test-check`. At most one; it needs an approval and a `code` step before it, and may not run beside a step with `edit`.
- Both checks run side by side: one message then holds all that was found. (call)
- A pipeline that has begun keeps its scheme and so gets no review; its Ready page says "Not reviewed". The same for a `pipeline.toml` without the step.

## Running revmux

- One round for each repository with commits since its start, one after another. No commits: done, "Nothing to review".
- jirmux writes the input: the range, the approved solution with its decisions, the disputes so far with their reasons, and that the repository's `AGENTS.md` and `CLAUDE.md` are its rules.
- Everything of it stays in `~/.jirmux/pipeline/<KEY>/revmux` (`0700`). revmux is started from there with a config folder of jirmux, so neither the repository's `.revmux` nor the user's own changes the review. (call)
- It gets what `claude` gets elsewhere: the user's variables (`agent_env`; on this Mac `claude` is refused without its proxy), the PATH of `launch::script`, git that writes no index.

**Only reading.** revmux takes `claude` from PATH, so jirmux puts a script of its own there first. It drops revmux's permission flags and sets the boundary of Read access: `dontAsk`, no settings, hooks or MCP servers, the tools Read, Grep, Glob and Bash, and Bash only for git that reads. A flag it does not know makes it refuse to start, so an update of revmux cannot widen anything in silence. A `codex` beside it always refuses.

Tried on 2026-12-29 with revmux 0.2.8 and Haiku in a throwaway repository: a whole review ran this way and found the planted bug; run directly twice, the wrapper refused `touch`, a redirect, `git commit`, `curl` and `git diff --output`, and let `git log` through.

| Case | What happens |
|---|---|
| Started from Finder | works by the PATH above; revmux itself is looked for in `augmented_path` |
| No codex | nothing changes: `claude-only` does not use it |
| No revmux | the step needs the user: "revmux is not installed", **Try again** or **Go on without a review** |
| Exit 0 or 1 | a result |
| Exit 2, a report that cannot be read, a reviewer that dropped out | once more by itself, then the user; never a clean review |
| 30 minutes for one repository | stopped, a failure (call) |

Found while planning, with 0.2.8: every `claude` of revmux leads a process group of its own. On SIGTERM revmux ends them all; killed outright it leaves them running. So a review is stopped by SIGTERM first, and what is left below it is killed by group. A usage limit and the time it resets stand in the round's `agents/*.jsonl`, as in a chat. An empty `--config-dir` gives the built-in prompts.

**Go on without a review** is only the user's, in any task, and Ready says so.

## Findings

- What counts: `confirmed`, `refined`, `unverified`. `pre_existing`, `immaterial` and open questions are only shown.
- jirmux numbers them through the whole run (`R1`, `R2`), as revmux's own ids start anew. A later review is given the earlier findings with their answers, and is told to begin the title of one that is still there with its number. Such a finding keeps its number; any other is a new one. (call)
- A new review replaces the result before it. One called `fixed` is closed unless it is raised again. Minor ones never sent, and disputes, stay on the list until they are sent, fixed or decided by the user.
- A disputed finding that is raised again stays disputed: it is not sent, takes no round and does not count as grave. The user sees that the reviewer insists.
- A result holds for the commits it was made on, by the rules Unit QA has now: when `code` works again the review is stopped and later made anew; if the commits are the same afterwards, the old result stands.
- Findings leave only when no check runs any more, all in one message. The user's button waits for that too.
- The Implementer's block then needs `answers`: for each review finding `fixed`, or `disputed` with a reason. One left out is sent back like any bad block. Findings of the tests cannot be disputed.

## The loop

**A round** is one message of findings to the Implementer, sent by the rule, and the checks after it. Three messages at most, so at most four reviews.

- The first round sends everything. Later ones start only for **grave** findings: `critical`, `major`, and all of Unit QA's. Minor ones found later go along if a round starts anyway, else they are listed on Ready.
- A round takes a place among the tasks at once, like a start; without one it waits its turn. (call)

**The rule sends** when all of this holds: the task is handed over, not paused and not done in Jira; both checks have ended on the commits there are; grave findings are left, or any in the first round; and nothing below holds it.

**It stops and calls the user**, with the reason in the Inbox row:

| Reason | When |
|---|---|
| Rounds used up | grave findings after the third |
| No progress | the Implementer calls something fixed, or leaves a test finding, and there is no new commit |
| No progress | there are as many grave findings as the round before, or more, and one is in the same place: the same test point, or the same file |
| The task has changed | it was analysed again after the approval (call) |
| Tokens | the reviews of the task have used more than the setting allows |

Once it has called the user, the loop is theirs, as with approvals: later findings wait as well. (call) They choose:

- **Send to the Implementer**: one round, then the findings come back to them.
- **Fix by itself again**: the loop goes on, counting from zero.
- **Accept as it is**, or the Implementer's chat.

Each choice also settles the reason: a changed task is not named again until the next analysis. When the tokens are used up there are no findings of the new commits yet, so the choices are **Review anyway**, which allows the same amount once more, and **Go on without a review**. The amount limits only the automatic loop.

Only the reasons in this table make the loop the user's. A question, stored data, a missing revmux, a failure or a dispute holds its step alone; once that is settled, the loop goes on with the rounds that are left. (call)

**Accept as it is** covers all that both checks have found, disputes too. It and **Go on without a review** hold for the commits they were said about: after new ones the checks are asked again, so an old click never lets new code pass. (call)

A new approved solution or a changed decision starts the loop from zero: the user has just decided.

**Disputes.** They do not hold up the loop. A fix that only disputes and commits nothing leads to no new check. When nothing else is left, and before Ready, the review calls the user with all disputes, each finding beside the Implementer's reason: **Agree with the Implementer**, or **Have it fixed** for those chosen, which then cannot be disputed again. That message takes no round. The same without a hand-over.

**Without a hand-over** nothing is sent by itself. Findings of both checks stand with the button, all severities, as often as the user likes.

Tasks handed over before this update were given to a factory without a loop: theirs waits for the button too. (call)

## What happens in between

| Event | Unit QA and `code` | Review and loop |
|---|---|---|
| Pause | as now: work ends, nothing new starts | the same; findings are sent after Continue |
| Stop | interrupted | revmux and all below it are killed; Continue begins the review again |
| Usage limit | waits for the reset | the same; no review starts while a limit holds everyone. No round is counted |
| Restart | `code` and the check wait for Continue | the review begins again by itself, once for the same commits, then waits for Continue. Rounds, answers and disputes are saved |
| New solution, changed decision | told, works again | stopped, its result dropped, the loop from zero |
| The user writes to the Implementer | works again | stopped; checked anew if commits changed. Takes no round |
| The task leaves the board | paused | paused |
| Close, quit | ended | killed |

A half-finished review is lost with its tokens: revmux cannot go on from the middle.

## Tokens

- **One review at once** in the whole app (Settings → Pipeline, "Reviews").
- The first review of a run is a whole one: four reviewers, a merge and a verification. One after a fix has a single reviewer (`bugs`, `impl`), told to read the commits since the last review and whether they put the findings right. After a new solution it is a whole one again. (call)
- **Tokens for the reviews of a task**: 15M (Settings → Pipeline, call). Looked at before each review but the first; above it the loop calls the user. A review that runs is not cut off.
- The same commits are never reviewed twice. The step shows its tokens like any other.

The cost of the short review is not known yet; the live test measures it, and the 15M are corrected by that.

## Screens

- The diagram gets the step Review. Its panel: findings by repository, the gravest first, with file, line, text and suggested fix, the Implementer's answer, and the round ("Round 2 of 3").
- Working: which repository, and whether it looks or verifies.
- The Inbox names the reason: "3 rounds, 2 findings left", "no progress", "2 disputes", "stored data changes".
- Ready: the commits that were reviewed, the rounds, minor findings left, disputes the user agreed with, whatever was accepted or skipped. If a branch has moved since: "Changed since the last check" and **Check again**.
- Settings → Pipeline: both limits, and whether revmux was found.

## What stays true

- The rules are pure code in the engine; no model presses a button. The reviewer approves nothing: an empty review only lets the engine's rule go on.
- No push, no writing to Jira. In the pipeline git gets one more reading command, `diff`.
- Old `run.json` files are read: new fields have defaults, and missing ones mean the more careful choice.
- AGENTS.md, README and the roadmap are brought up to date; AGENTS.md gets revmux as the fourth way to run `claude`.

## To check first while building

- How often a later review gives the number of an earlier finding. Where it does not, only "the same file" tells a repetition.
- With the real `claude`, several times each: the reviewer cannot write; a planted bug is found, fixed and reviewed again; a wrong finding is disputed; a migration is held by its text, and by its files when the text is silent.

## Left to the builder

Names of types and events; the word lists in detail, with tests for both languages; the texts of the prompts; the look within the app's styles; the split into commits.

## Known limits

- The signs are words and patterns. A migration under an unusual name, which the solution does not mention, passes both checks.
- The Implementer has the user's rights and could run a migration itself before jirmux looks at the files.
- "The same place" is the same file: two different bugs in one file may end the loop early, and one moved to another file is taken for progress.
- Text in the code can mislead a reviewer. It cannot act, but its findings reach the Implementer.
- After a crash of jirmux a review it had started runs to its end, unheard, and costs its tokens.
