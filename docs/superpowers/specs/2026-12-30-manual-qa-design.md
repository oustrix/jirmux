# Manual QA

**Why:** unit tests, a linter and a review say nothing about how the task is tried by hand on the stand. The user writes that plan alone, after the code. An agent can write it, and a plan made from the solution before there is code also shows where the code went another way than was agreed. The last of the checks of part 5b of `docs/roadmap.md`.

**Not goals:** running anything on the stand (Tilt comes later), marking points as passed by hand, sending back what the user finds on the stand, writing to Jira.

**A failure would be:** false differences that send the loop round for nothing; a plan with invented addresses; a branch that is ready held up by a plan.

## Approaches

- A. Beside the code, from the solution (the first design). No time is lost, but requests, fields and migrations are guessed.
- B. After the code. Exact, but it describes what the code does, not what was agreed.
- C. After all checks, once. The cheapest exact one, with the fault of B.
- **A and then a comparison with the code** (picked by the user, 2026-12-30): the plan is an expectation that is independent of the code, and the comparison makes it exact.

The reviewers of revmux are told the solution too and look for code that does something else. They go from the diff, one repository at a time; Manual QA goes from what a person sees, through all repositories. It judges behaviour only.

## The scheme

```
approval ─┬→ Test plan ┄► Code ─┬→ Check the tests ──────┐
          ├→ Code               ├→ Review, Lint ─────────┼→ Ready
          └→ Stand plan ────────┴→ Check the stand plan ─┘
```

- New agent `manual-qa`, access `read`. Steps `stand-plan` (result `stand_plan`, after the approval) and `stand-check` (result `stand_check`, after `stand-plan`, `test-plan` and `code`). A run that has started keeps its scheme.
- The Implementer is not told the plan: it would write to it, and the comparison would show nothing.
- `Scheme::check`: one of each at most, both with `read`; a plan needs an approval before it, a check also a plan and a step that writes code, and no step that may change files beside it.

## Stand plan

- Block: `points` (`id`, `check`, `steps`, `expected`, `why`), `prepare` (what the stand needs first), `unknown` (what the agent could not find out, such as an address), `text` (why there is nothing to try; needed when there are no points).
- A point keeps its number in later plans, a new one gets the next.
- A new solution is told to it as to Unit QA. Another plan drops what the last comparison has found.

## Check the stand plan

- Told: the solution, the stand plan, what unit tests check, what the Implementer says, the worktrees with the commit each started from.
- Block: the whole plan again, exact now, each point with a `verdict`:
  - `holds`: the code does what the plan expects;
  - `changed`: it does it otherwise, and the solution allows that. The point is brought in line, `note` says what changed; jirmux keeps what was expected before;
  - `differs`: it contradicts the solution or a decision taken. `note` says how, `repo`, `file` and `line` where;
  - `added`: a point the plan did not have.
- Sent back as a bad block: a point of the plan without a verdict or with two, one that is not of the plan and not `added`, no `steps` or `expected`, `changed` or `differs` without a `note`, `differs` without a repository of the task and a file.
- It is a check like the others: it holds for the commits it was made on, new ones have it made anew in the same chat, and what it finds goes back together with what the others find, in the same three rounds.
- Files that are not committed do not matter to it: the tests beside it may leave some, and it can change none.

## Findings

- Each `differs` is a major finding in the run's `Book`, beside those of the review and with a number from the same row; `Finding.point` tells whose it is. So the Implementer answers, disputes and is sent them as before.
- A later comparison knows a finding by its point, until the user has settled it: what differs there on later commits is a new finding. One that is disputed and found again: the agent insists. As with the review, one that was disputed stays for the user also when the agent gives in.
- Each check opens, drops and takes only its own findings. Disputes of both are settled at once, on either panel, which then shows all of them.

## When it fails

A step of Manual QA that failed, has no result or asks something can be left out: "Go on without it". Without a plan there is nothing to compare, and the check is done by itself. The ready page says which was left out.

## Screens

- Panels: the plan; for the check the verdicts with their notes and findings, then the plan. The ready page has the plan with Copy, in both forms Jira takes, as for a research.
- `Why::Stand` in the panel, the Inbox and on the cards: "the code differs from the solution".

## Known limits

- It reads the code and runs nothing: `holds` means "as far as the code tells".
- The headings jirmux adds to the copied plan are in English; the agent writes in the language of the task.
- It and the review may find the same thing. The Implementer answers both.

## Order of work

`stand.rs` (types, reading, faults, Markdown) → scheme and agent → the book → the engine → prompts → the view and commands → the frontend → docs → a live run.
