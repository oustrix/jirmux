# Diff tab, part 3b: review

Screen approved on the mockup of 2026-12-22 (`.superpowers/brainstorm/17408-1797956304/content/review-comments.html`), variant 1; approach A picked in the chat the same day.

**Why:** a branch is reviewed and its comments are fixed without revdiff.

**Goals:** comments on lines and ranges, sent to a chat as one message; they survive a refresh of the diff and a restart; files marked as viewed; a link from an edit in a chat to the file in the diff.

**Non-goals:** threads, answers of the agent next to a line, "sent" comments kept in the diff, comments in Bitbucket.

**Anti-goals:** a comment lost without a word; a comment shown at a line it is not about; the diff getting slower or jumping while a comment is written.

## Approaches

- **A. In the UI, `localStorage` (picked):** the Diff settings are there already, only the UI reads the data, no races between a write and a poll. A few lines of code around each comment end up in the WebView's storage.
- B. `~/.jirmux/reviews/<KEY>.json` through the backend: next to jirmux's other data, but new commands and delayed writes for data only the UI needs.
- After sending, comments that stay as "Sent" until resolved: rejected, closing them is work and after large edits their lines are gone.

## Behaviour (decided with the user)

- A click on a line number opens the editor, a drag over the numbers picks a range. Cmd+Enter or Save saves, Escape or Cancel leaves. A comment has Edit and Delete.
- A comment remembers its lines and those around them and is found again after each update. When its lines are gone it stands at the top of the file with the old text. When the file is no longer in the diff, the comment is reachable from the bottom bar.
- Comments to the whole branch and to uncommitted changes are common; each commit has its own.
- The bottom bar: how many comments, in how many files, Delete all, "Send to chat ▾" with the task's chats and "+ New chat". A pick sends at once: one message for all repositories of the task, with file, lines, code and comment. Then the chat opens and the comments are gone from the diff. After a failure they stay. A chat open elsewhere asks first.
- Viewed: a checkbox and the key `v`. The mark is tied to the file's content, not to its time: a commit without edits keeps it, a changed file loses it. "1/3 viewed" in the toolbar.
- An edit in a chat has a link "Open in Diff": the file in its repository.
- Works in Unified and in Split, on the old and the new side.
- The file list shows how many comments a file has; the Diff tab shows how many the task has.

## My calls

- An unfinished comment is kept on every keystroke, so a refresh, another file or a restart does not lose it. It is not sent; Send is disabled while one is open.
- Escape closes an editor that is empty or unchanged; with new text it does nothing, Cancel drops it. Escape never leaves the task from the editor. Picking other lines saves the text of the open editor.
- A range stays on one side in Split. In Unified it may cover removed and added lines.
- Lines are found only by exact text, right after the lines that stood before them; new lines may come below. Anything else means "gone", even if the lines are still somewhere; never a guess.
- Delete all asks for confirmation.
- "Open in Diff" switches to the whole branch, as the edit may be committed by then. A file without changes there gets a note.
- The message is in English, the comments as they were written.
- The content of a file is told by the backend: a hash made in jirmux, no new git command.
