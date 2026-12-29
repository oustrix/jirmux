# Pull requests tab (stage 4a)

Approved in the chat on 2026-12-23 on the mockup `.superpowers/brainstorm/73189-1798014387/content/pull-requests-tab.html`, with a Refresh button added.

**Why:** a task goes from the board to merged pull requests without a terminal.

**Goals:** the user pushes a branch by a click; an agent is asked to open the pull request; the tab shows how far each branch of the task has got, in every repository.

**Non-goals:** merging, reviewing or declining pull requests; pull and rebase; asking Bitbucket itself. Removing Rex is part 4b, with its own plan.

**Anti-goals:** a force push; a push to a base branch; a push the user did not click; commits pushed that the user has not seen counted; a branch shown as merged when it is not.

## Approaches

- **A. An own tab (picked by the user):** repository → branches → steps. A task has several of each.
- B. A strip in the Diff tab: next to the code, but one repository at a time.
- State of pull requests: from Git and from what Bitbucket MCP answered in the task's chats (picked). Asking Bitbucket directly needs another token and client.

## Behaviour (decided with the user)

- Three routes, found from the history: branch → `test` then `test` → `master`; `feature/K` → `test` and `feature/K-master` → `master`; branch → `master`. The first target can be changed.
- Branches: the task's worktrees, and other local branches of those repositories with the key in their name.
- Push: a click, never force, always with an explicit remote name: the upstream's when it is the branch's own (not a base branch, not the branch it was made from), else `feature/<name>`, editable until then. Never to a base branch.
- `test` → `master` can be asked for once the branch is in `test`; it says how many commits go along and how many are the branch's.
- Refresh runs `git fetch`, only on a click. Errors are readable: rejected, SSH key, VPN.
- "Ask for a pull request ▾" sends a message to a picked chat or a new one.

## My calls

- The staging branch is not hardcoded: it is the branch most recent merges into the default branch come from, when it makes more than half of them.
- "Merged" needs both: no commit of the branch is missing in the target, and a merge commit of a pull request from it (or a pull request known from a chat). A fresh branch without commits is "nothing new".
- A push names the commit the tab showed; if the branch has moved, it is refused and the tab reads again.
- An open pull request may have been declined without jirmux knowing, so it can be asked for again.
- The chat is told not to push.
- Known gaps: a pull request open but never mentioned in the task's chats is not shown; squash merges are not recognized as merged.
