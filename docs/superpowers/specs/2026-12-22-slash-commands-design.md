# Slash commands and skills with completion

Behaviour approved in the chat on 2026-12-22.

**Why:** commands typed by hand already work in a chat, but their names have to be remembered.

**Approaches**
- The list from `initialize`, which `chat::account` already asks for the models (picked): Claude Code itself resolves plugins, aliases and bundled skills, and no new process is needed.
- Reading the folders of skills and plugins: repeats Claude Code's own rules and would drift from them.
- The list of the chat's own process: there is none before the first message, which is often a command.

**Behaviour**
- The list opens over the composer while the message is `/` and a name without a space, and closes after the space: arguments follow.
- Search goes by name and aliases: exact, from the start, from the start of a word (`/brain` finds `superpowers:brainstorming`), anywhere. Otherwise in Claude Code's order.
- A row: name, argument hint, one line of description.
- Up and Down choose; Enter, Tab or a click put `/name ` into the message and do not send it. Enter on a command typed in full sends it. With nothing found Enter sends as usual.
- Escape closes the list, and only it; typing opens it again. Losing the focus closes it.
- Typing `/` shows the known list at once and asks Claude Code for a new one (about 1.2 s, no message, nothing spent), once per opening. A skill just written shows up in the open list.
- Not offered: commands that need a terminal, internal and removed ones, and `/clear`, which jirmux refuses. Typed by hand they are sent as before.

**Checked with Claude Code 2.1.355**
- The list is the same in the home folder and in a task's folder (97 commands).
- A running process notices a new skill itself and tells it with `commands_changed`; nothing has to be reloaded.

**Limits:** the short `claude -p` starts no MCP servers, so their prompts are not listed. Only a command at the start of a message is completed.
