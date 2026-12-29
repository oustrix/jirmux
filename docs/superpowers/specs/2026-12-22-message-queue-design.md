# Messages while the agent works

Approved in the chat on 2026-12-22.

**Why:** correct the agent on the go, without waiting for the turn to end or typing into a dead composer.

**Approaches**
- Claude Code's own queue (picked): a message sent during a turn is read right after the current step.
- The same with `priority: "later"`: waits for the turn's end; no correcting on the go.
- A queue in jirmux: full control, but the same drawback, and it repeats what Claude Code has.

**Behaviour**
- Send works while Claude works or waits for an answer. Waiting messages are above the composer, each with Edit and Remove; when Claude takes one, it moves to the feed.
- Edit takes the message back into the composer, in front of a draft. If Claude has already read it, an error says so.
- Stop and Deny cancel what waits; when the process dies or the chat moves to Rex, jirmux uses its copy. These stay as "Not sent" with one Send for all, until the user sends, edits or removes them.
- "Not sent" lives in memory only: quitting and updating ask first.
- Messages read in the middle of a turn (`queued_command` in the transcript) are shown in the history, also of chats from Rex.
- The draft leaves the composer at once on Send and comes back if sending fails, also when the chat was left meanwhile.
- Slash commands wait for the turn's end (Claude Code does it).

**Limits:** `cancel_async_message` and `command_lifecycle` are undocumented. When a cancel is not answered in 5 s, the message stays and an error is shown.

**Not here:** completion after `/`; reordering; keeping the queue on disk.
