# The Diff and Pull requests tabs

Read before changing `review`, `pulls`, `git` or `bitbucket` in `src-tauri/src`, or these tabs in `src`. Which git commands may run, and when to push, is in `AGENTS.md`.

## Layout

- `src-tauri/src/review`: the Diff tab: a worktree's changed files and one file's lines, read with git
- `src-tauri/src/pulls`: the Pull requests tab: how far the task's branches have got; `push`: the push and the fetch; `draft`: what a new pull request says at first

## How it works

- The Diff tab: `diffRows.ts` (pure: lines, changes, folding, side by side, changed words, folders) and `highlight.ts` (highlight.js with chosen languages, tokens instead of HTML), `DiffTab` holds what is chosen, `FileDiffView` draws one file. A file is asked for by the `from`/`to` of the list it is in, and read again only when `from`, `to`, its `stamp`, status or old path changes, or after a failed read
- Review comments: `review.ts` (pure: what a comment remembers, `locate` finds its lines again by exact text, only right after the lines that stood before them (new ones may come below, not between), or tells that they are gone, the message to a chat), `reviewNotes.ts` (where all comments are now, before sending), `useReview` (a task's comments, open editor and viewed marks in `localStorage`, `jirmux.review-{comments,draft,viewed}:<KEY>`; every keystroke is saved), `useViewed` (a mark is a file's `stamp` and content hash; `get_file_id` is asked once after a file is marked, and then only when its stamp changed), `ReviewBar` (sending; comments go only after `send_chat_message` succeeded), `diffPlace.ts` (`showInDiff` points the tab at a file from elsewhere). The rows of `FileDiffView` are memoized and must not be drawn again while a comment is typed or lines are picked
- The Pull requests tab (`PullsTab`, `pulls.ts`): repository, its branches (worktrees of the task and local branches with its key), the steps of each to the default branch. The staging branch is found from the history (`pulls::find_staging`), never by its name. Whether a branch's commits are in the target is told by git alone, as of the last fetch; Bitbucket adds open pull requests and the merges git does not see (`Reader::landed`: a squash). It is asked by `load_pull_requests` (tab opened, Refresh); `Bitbucket::create` adds the new one itself and asks again only after a failure. The poll of `get_pulls` never asks, nor reads the Keychain: it tells what the connection (`AppState.bitbucket`) remembers; another connection starts anew. A failure of git is told (`RepoPulls.error`), never taken for "nothing". The form of a new pull request (`PullForm`) is kept while the user is elsewhere

## Rules

- `review` only reads: no optional locks, no refresh of the index (`diff.autoRefreshIndex=false`, so files whose time alone changed are filtered out by hand), no external diff, textconv or fsmonitor (clean filters of `.gitattributes` still run: git needs them to compare). The base is found from the reflog, never from the branch's name; paths from the UI are used only inside a worktree of the task
