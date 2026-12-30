# A large task in parts

**Why:** one Implementer does the whole task, in several repositories too, and the graph of the steps is the same for every ordinary task. A task that changes four repositories is one long chat, one after another, though most of the work could go side by side. Part 3 of stage 6 in `docs/roadmap.md`.

**Not goals:** parts smaller than a repository, a graph drawn or edited by the user, a review for each part, agents that talk to each other.

**A failure would be:** two agents changing one worktree; a small task cut up for nothing; a finding that reaches an agent who may not fix it; work of a part that a new solution leaves behind unseen.

## Approaches

- **The approval puts the parts in place of the step that writes code** (taken). A run has a scheme of its own, and the engine runs any graph: starting, waiting, the questions, a restart, the Inbox and the diagram are there already. What has to be new is where there was one writer: who gets a finding, and whose worktrees are looked at.
- A pipeline of its own for each part, with a parent that waits for them. Each would have its own review and loop, but it needs a second engine above the first, and a change of a contract between repositories is reviewed by nobody.
- One Implementer with subagents. Costs a prompt only, but a model would run the graph: nothing proves that a part was done, and none can be stopped or asked by itself.

## The parts

A solution may have `parts`:

```json
"parts": [
  {"repo": "proto", "does": "Add the field `limit` to `Quota`", "after": []},
  {"repo": "api", "does": "Fill and check the limit", "after": ["proto"]},
  {"repo": "web", "does": "Show the limit", "after": []}
]
```

- A part is a repository. With parts, every repository of the solution has exactly one; `after` names those it waits for; no cycles. Fewer than two are none. What does not fit goes back to the Architect as a bad block.
- The Architect is told to name parts only for a large task, and to fix the contract between those that go side by side in `text`.
- The card of the solution shows them with all that is sent on. The words of `does` are looked at for stored data like the rest of the solution.
- The rule may accept a solution with parts like any other.

## The graph

- With the approval the step that writes code is replaced by one for each part, with its agent, task and access, `code/<repo>`. What came after the step comes after the parts that nothing waits for.
- Only where the scheme has exactly one step with `edit` access; in any other scheme of the user's the parts are dropped, and one agent goes through the steps as before.
- `Scheme::check` lets two steps that change files stand side by side only when both are parts and share no repository. The scheme with the parts is checked like any other, also when it is loaded.
- A part is told the whole solution, its own part, the results of those before it, its worktrees, and those of the others as read only. Of the test plan it gets the points of its repositories.
- When a part ends, only its worktrees are looked at: another may be at work in the rest. One that a new solution took from it is among them until its new part begins: nothing uncommitted may be left there.

## The checks

They look at the whole task, once all parts are done: a break between two repositories is seen only there. Findings of the review, points of the test plan and failed commands go to the part of their repository; so do its answers. A failure outside the plan is text: it goes to the parts whose repository it names, or to all. The rounds, the tokens and the disputes are counted for the task.

## A new solution

- Before any code step has begun the task is divided anew.
- One that has begun undivided stays so.
- A part that has begun never goes: it holds commits. When the new solution leaves its repository out, it is told to take its work back. A repository that is new gets a part. When the new solution names no parts, the old order stays, and new repositories come last.
- Parts that have begun are all told the new solution; one that waits for another begins after it.

## More repositories

A part that asks for a repository gets it as its own, after the user's click as today. One that is another part's is refused by jirmux: the agent has to say in words what it needs there. When a new solution makes a part of a repository that another one was given, the new part begins after that one, whatever the solution says: it may be at work there still.

## Limits

A task takes one place among the tasks at work, as before. In it no part begins while three are at work: a constant, until real tasks show what it should be. Parts that go on, after findings or a new solution, may exceed it, as with the other limits. The tokens of a task are in the header of the Factory tab, those of a part in its panel.

## Known limits

- A part that is reopened after a finding does not reopen those that were built on it; the next review sees what broke.
- An Implementer is told to leave the other worktrees alone, not kept from it. What it commits there is reviewed with the rest.
- Parts side by side cannot see each other's work until both are done.
