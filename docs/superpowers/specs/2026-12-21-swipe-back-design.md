# Swipes between the board, Planning and a task

## Why

On macOS a two-finger swipe moves between screens. In jirmux an open task could only be left with the button or Escape. The swipe should work and look good: the page follows the fingers.

## Goals and non-goals

- Goal: a swipe to the right leaves a task for the view it was opened from; swipes on the board and Planning move between the two; a closed task never comes back with a swipe.
- Non-goals: swiping out of Settings, reopening tasks with a swipe.

## Approaches

- A. Recognise the swipe from `wheel` events: the screen switches at once, without following the fingers.
- B. WKWebView's own gesture over the browser history (tried first): it shows a snapshot of a visited page, so a Planning not opened yet has nothing to show, and the history keeps a forward entry for a closed task that cannot be dropped.
- **C. A strip of pages with CSS scroll snapping**: follows the fingers like B, with live pages on both sides, no native code and no history.

## Design

- `Pager` puts pages side by side: board, Planning, and the open task to the right of the view it was opened from (opened from the board, it takes Planning's place, which is hidden meanwhile).
- The nearest page is the current one; the others are `inert`. A task is unmounted only once the strip has come to rest on another page.
- The view switch, opening a task, the Back button and Escape scroll the strip smoothly; at once with reduced motion.
- The board and Planning stay mounted, which keeps their scroll positions and the day-off draft. Planning polls Jira only while it is the current page.
- An element with `data-no-swipe` (the worktree confirmation, a repository picker that Escape would close) keeps the strip in place.
- Wide code blocks and tables scroll first; the next swipe from their edge moves the page. WebKit does this itself.
