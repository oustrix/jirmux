# Steps that run a command

**Why:** the reviews and Unit QA are models that judge. A linter needs no judge: its exit code tells. The last but one point of part 5b of `docs/roadmap.md`; each part of a large task (stage 6, part 3) will need it too.

**Not goals:** Manual QA, an editor for the scheme, commands of the user's own per repository in Settings, commands that change files.

**A failure would be:** "passed" when nothing ran; the Implementer sent to fix what was there before the task, or a linter that is not installed.

## Approaches

- **A step of the scheme that jirmux runs itself** (taken): no tokens, no agent that could skip it or read its output wrongly, and the loop, the restart and the Inbox are there.
- The Implementer is told to run the linter before it ends: costs a prompt only, but nothing proves that it ran. It is told of the command all the same, so that most rounds are spared.
- Unit QA runs it: its proof of a run exists, but it costs a turn and mixes two verdicts.

## The step

```toml
[[steps]]
id = "lint"
name = "Lint"
kind = "command"
after = ["code"]
command = 'golangci-lint run --allow-serial-runners --new-from-rev="$JIRMUX_START"'
when_file = ".golangci.yml"
```

- It runs in the worktree of every repository with new commits, one after another, by `zsh -lc`, with the user's variables and `JIRMUX_START`, the commit the task started from. With `when_file` only where that file is.
- The built-in scheme has this very step, beside the review and the check of the tests. Tried on 2026-12-30 in three repositories of the root: 6 to 26 seconds, and only new code is looked at.
- `Scheme::check`: an approval and a step that writes code come before it, no step with `edit` access beside it; `command` is not empty; `when_file` stays inside the repository. There may be several. A run that has started keeps its scheme.

## What it ends in

- Exit 0 in all of them: done. Any other code is a finding, with the end of the output (8 KB). It is dealt with together with what the other checks have found: sent by the rule in the loop, else by the user. It cannot be disputed.
- Not a finding but a failure of the step, for the user: the command is not found or cannot be run (126, 127, or zsh cannot parse it), it was killed (also a part of it: codes 129 to 143), it took more than 15 minutes, the worktree has uncommitted changes afterwards, new commits came. Try again, or Go on without it.
- A result holds for the commits it was made on, as with the other checks.
- In the loop the same output again is no progress; another output is, as fewer lines are left. Three rounds stay the limit.
- After a restart of jirmux it runs anew by itself: it costs nothing.

## Known limits

- A linter that cannot load the code or its own settings fails with a code like any other: it goes to the Implementer. So does a pattern of files in the command that matches none.
- A command beside the check of the tests sees the files the tests write, and the other way round.
- After a crash of jirmux a command it had started runs on without a limit of time, and the next start begins another beside it. A normal quit ends it.
- A program that is missing behind a leading `!` passes, as `!` turns 127 into 0. Such a command needs a guard: `command -v rg >/dev/null || exit 127; ! rg TODO src`.
- `=name` for a program that only the user's profile puts in PATH is refused as a command that cannot be run: the look at the syntax does not read the profile.
