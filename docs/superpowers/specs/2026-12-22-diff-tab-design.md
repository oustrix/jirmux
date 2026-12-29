# Diff tab, part 3a: looking through the code

Approach A and the behaviour approved in the chat on 2026-12-22; "I like how revdiff looks, look at it". Comments, viewed marks and links from the chat are part 3b.

**Why:** the code of a task is reviewed in jirmux, revdiff is not needed.

**Approaches**
- One file on screen, drawn by jirmux (picked): large branches stay fast, the diff can refresh under the reader, comments of 3b have a place.
- All files in one feed: needs virtualisation at 57 files, harder to refresh and to anchor comments.
- A ready diff library: heavy, and a second diff style next to the chat's.

**Behaviour**
- Tab "Diff" after Chats. Toolbar: repository, scope, base, Unified/Split, Full file/Changes, totals.
- Scope: whole branch with uncommitted changes (default), uncommitted, one commit (merges left out of the list).
- Base: the user's choice for this worktree, else the reflog's "Created from", else origin's HEAD, `master`, `main`. A branch is never its own base. The diff starts at the merge base with the local or the `origin` base branch, whichever is closer to HEAD.
- File list grouped by folder, status letter, counts. `vendor` and `node_modules` are folded.
- From revdiff: the whole file is shown and opens at its first change; full-width tinted rows; changed words are brighter; folder names in the accent colour; a status line with "hunk 2/7".
- Keys, by position so that a Russian layout works: `j`/`k` files, `[`/`]` changes, `s` split, `c` changes only.
- Binary files get a note. A diff over 3000 changed lines waits for a click. A file over 5000 lines opens as changes only.
- Refresh every 3 s while visible. The open file is read again only when its stamp changed. File, scope and scroll position survive leaving the tab.

**Git:** `diff`, `log`, `reflog show`, `merge-base`, `ls-files`, read-only: no optional locks, no index refresh, no external diff, textconv or fsmonitor.

**My calls:** highlight.js with chosen languages; colours follow revdiff's Catppuccin syntax themes on jirmux's own background; long lines wrap.
