# Unit QA

**Why:** a finished `code` step says only that the Implementer thinks so. The user wants somebody else to say what the unit tests must check, and to see that it is really checked. The first of the checks of part 5b of `docs/roadmap.md`; the whole is in `2026-12-23-agent-pipeline-design.md`, which this follows but for the two points under Approaches.

**Not goals:** the automatic fix loop, revmux, Manual QA, command steps, an editor for the scheme.

**A failure would be:** "all passed" when no test ran; findings lost; a check of code that is not the code committed.

## Approaches

- The check is a **chat** (picked by the user), not a one-off run as in the first design: stop, retry, limits and restart are there already, and the user can ask why a point failed. Its answer has no schema but a `jirmux-result` block, sent back when it does not fit.
- Findings go back **by the user's button** (picked by the user). The automatic loop comes with revmux and will press the same button.

## The pipeline

```
approval ─┬→ Test plan ┄┄ while it works ┄┄► Code
          ├→ Code ─────┐
          └  Test plan ┴→ Check the tests → Ready
```

- New agent `unit-qa`, access `commands`. Step `test-plan` (access lowered to `read`, result `test_plan`), step `code` with `receives = ["test-plan"]`, step `test-check` (result `test_check`) after both. A run that has started keeps its scheme.
- **Access `commands`**: `read`, and Bash for the commands the agent lists (`commands` in its file): by default `go test`, `make test`, `mise run test`, `npm test`. Not a sandbox: a test runs code. Listed are only commands that run tests: each counts as proof. `go vet`, `go build` and `mise run` of the first design are left out for that: the last one runs anything.
- `Scheme::check`: at most one `test_plan` and one `test_check` step; `receives` only on a `code` step, only of a `test_plan` step that is neither before nor after it; `test_check` needs `commands`, and a `test_plan` and a `code` step before it. A step with `commands` works in the worktrees: like `edit` it comes after an approval and never beside another such step.

## Test plan

- Block: `points` (`repo`, `check`, `why`), `text` (what unit tests cannot check). Points are numbered by jirmux. `repo` is one of the approved solution. No points at all need a `text`.
- When the plan is there, or is another one, it is told to the receiver, in the middle of its turn too; a receiver that had finished works again. A receiver with a result waits for a plan that is not there yet ("Waits for the test plan") and is asked for its result again once it has read it.
- A new approved solution is told to Unit QA as well.

## Check the tests

- Told: the solution, the plan with its numbers, where the worktrees are and the commit each started from, and how to run a command that counts.
- Block: `points` (`id`, `verdict`: `passed`, `failed`, `missing`, `test`, `note`), `failures`: what else fails.
- Sent back as a bad block: a point without a verdict, twice or unknown; a `passed` or `failed` one without the name of its test; a `passed` point in a repository where no test command succeeded; a command that failed last time it ran while no point failed and `failures` is empty.
- **What counts as run** is found by jirmux in the chat's stream, not told by the agent: `cd <worktree> && <listed command> …` in the foreground, with nothing after or beside it (`|`, `;`, `&`, `>`, except `2>&1`), as those hide the exit code.
- A result holds for the commits it was made on. When `code` ends, the commit of each worktree is kept; when the check ends they have to be the same, with nothing uncommitted. Else the step fails, says what changed, and Try again checks anew. Nothing is reverted.
- When `code` works again, the check is stopped and waits. Afterwards it is made anew, unless the commits and the plan are the same: then the old result stands.
- Findings (`failed`, `missing`, `failures`): the step needs the user (`Why::Tests`). **Send to the Implementer**: tells the `code` step, after which all is checked again. **Check again**. **Accept as it is**: done, and the ready page says so. A question in the check's chat changes none of it.
- A plan without points needs no check: the step is done by itself and says so.
- After a restart a check stands as interrupted, like an `edit` step.

## Screens

The panels list the points by repository, for the check with its verdict and test; the ready page has them too. The diagram draws `receives` dashed. Settings → Agents: access "Run tests" and the list of commands.

## Known limits

- A command that matches no test succeeds in some tools (`go test -run Nothing`): it counts. The user sees the name of the test.
- A test that writes files git does not ignore fails the check, with the files' repository named.
