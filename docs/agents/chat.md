# Chats

Read before changing `src-tauri/src/chat`, or the chat in `src`. How `claude` is started and what it may do is in [claude-access.md](claude-access.md).

## Layout

- `src-tauri/src/chat`: chats: `manager` owns processes, state and requests, `feed` turns the transcript and the live stream into the same items, `diff` the lines an edit changes (`structuredPatch` of its result, the call's arguments before it), `process` runs `claude`, `context` builds what a chat knows from the start, `agents` finds chats open elsewhere, `agent` what a chat of the pipeline's agent is started with and may do, `model` the model chosen for each chat and the requests that switch it, `account` the models, defaults, commands and limits Claude Code tells, `notify` macOS notifications (`UNUserNotificationCenter`; none outside an app bundle, so not in `tauri dev`), `commands`
- `manager.rs` holds `Manager`; in `manager/`: `types` (what the UI and the pipeline are told, the trait `Host`), `state` (`Chat`, one chat between the messages of its process), `sending` (messages sent, queued and taken back), `events` (what a process says, and its end)

## How it works

- The note of an agent's chat names only the worktrees its own run was given (`context::Work`), never those that merely lie in the task's folder; when no run tells them (closed, made anew, broken, not loaded yet), it may change only what it changed before or the user names
- A chat belongs to a task when its cwd is `~/.jirmux/worktrees/<KEY>` (chats started in jirmux) or anything inside it (older sessions, one repository each); the UI says "chat", never "session"
- The backend owns running chats: a snapshot (`get_chat`), then numbered `chat-update` events (`useChat`). A message sent during a turn goes to Claude Code's own queue; `ChatMeta.queue` is jirmux's copy, followed through `command_lifecycle` (`held`: given back after a stop, a denial or a dead process, sent again only by the user). A message in the feed that Claude Code never wrote down goes back there too (`sort_messages`, once the process is gone); taking it out of the feed leaves a number out of `seq`, so the UI asks for the whole feed. `Manager::stop_idle` ends processes at rest (`Chat::rests`). Nothing about a running chat may live only in the UI; drafts and half-given answers are kept by `useKept`
- What needs the user: an open request, or a turn that ended and was not looked at (`ChatMeta.unseen`, set in `Chat::end_turn`; not after a stop, nor when a waiting message goes on). `Chat::news` gives it to `active_chats`; `Manager::tell_news` notifies once per request and once per ended turn, except for the watched chat: the one mounted in `ChatView` while the window has the focus (`useWatched` → `watch_chat`). `active_chats` feeds the board cards, `ChatSwitcher` (Cmd+J, in every page's header) and the "Not on the board" strip; `openChat` in `App` is the only way to open a chat from outside its task

## Rules

- Which chat is an agent's is kept in `~/.jirmux/agent-chats.json` (`0600`), and `chat-modes.json` has a mark of it too. A record that is lost or cannot be read is an error, never "the user's own chat": the chat would lose its bounds. The pipeline sends only by `Manager::send_to_agent`, which refuses a chat without a record, and `AgentChats` reads the file again when another jirmux has changed it
- A chat gets `--system-prompt-snapshot off`: otherwise a resumed chat keeps the context it was started with
- The permission mode of each chat is kept in `~/.jirmux/chat-modes.json` (`0600`) whenever it changes; a mode the transcript records later wins: Claude Code records a mode only with the next message
- The model and effort chosen for a chat are kept in `~/.jirmux/chat-models.json` (`0600`) and passed as `--model`/`--effort`; a chat without a choice gets neither, and `~/.claude/settings.json` is never written. A model used elsewhere or typed as `/model` wins, like a mode. `set_model` is answered late: ask `get_settings` only after its answer
- The rules of "Allow in this chat" are kept in `~/.jirmux/chat-rules.json` (`0600`), written as Claude Code's settings have them (`process::settings_rules`), and given to the chat's next process as `permissions.allow` of its one `--settings`; no settings file is written. An agent with Read access gets none of them
- Deleting a chat (right click on it in the list) only hides it: its id goes to `~/.jirmux/hidden-chats.json` (`0600`) and jirmux never shows it again; the transcript in `~/.claude/projects` is not touched. A chat that works or waits for the user cannot be deleted
