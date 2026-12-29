# Which chat needs me: board, notifications, switching

Stage 2 of the roadmap, first branch. Approved 2026-12-22 with a clickable mockup
(`.superpowers/brainstorm/*/content/attention-v2.html`).

## Why
Several chats already run at once, but only the Chats tab of an open task tells
which one waits. The user must see it from anywhere and get there in one click.

## Goals
- Board card: the most urgent state of the task's chats: needs you (permission,
  question, plan) > failed > finished > working, instead of the chat count.
- `Chats ▾` in the header of the board, Planning and the task, Cmd+J: all active
  chats, the most urgent first; a click opens that chat.
- macOS notifications for needs you, finished, failed; a click brings the window
  up and opens the chat.
- Finished and failed stay until the chat is opened. The backend remembers it.

## Rules
- No notification for the chat on screen in a focused window, nor for a turn the
  user stopped. A chat on screen in a focused window counts as seen.
- A click on a card still opens the task as before.
- "Not on the board" strip stays as it is.

## Non-goals
Settings for notifications, sounds, a side panel, stopping idle processes,
a click after jirmux has quit, taking back a shown notification.

## Approaches
- Notifications: own `UNUserNotificationCenter` code (chosen). The official Tauri
  plugin uses the old API: on macOS 26 it reports success and nothing is shown.
  The bundle must be signed as a whole, ad hoc is enough.
- Switching: a menu (chosen). A permanent side panel takes width from chat and diff.

## Risk, checked first
A click in a signed `.app` reaches the delegate: checked with a probe app.
