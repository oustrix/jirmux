# Model, effort and usage in a chat

Layout and behaviour approved in the chat on 2026-12-22 (mockup A).

**Why:** switch the model as in the terminal's Claude Code, and see what the user's status line shows, without opening Rex.

**Approaches**
- Controls in the composer, a status line under it (picked): what is changed is apart from what is watched, everything is seen without a click.
- The whole status line as one monospace row: familiar, but the model is far from the mode.
- Everything in the composer, limits in the menu: compact, but the limits are hidden.

**Behaviour**
- Next to the mode: `Opus 5.6 · medium ▾`. The menu lists the models Claude Code offers (older ones under "More models") and the effort levels of the chosen one.
- The choice belongs to the chat and survives a restart (`~/.jirmux/chat-models.json`). `~/.claude/settings.json` is never written; a chat without a choice gets no flags and starts with the user's defaults.
- Chosen during a turn, it is applied when the turn ends, like the mode.
- `/model` typed in the chat, or a model used in Rex, is taken over.
- Under the composer: context (percent, tokens / window), 5h and 7d limits with the time to their reset. Green, yellow from 50 %, red from 80 %. "—" while unknown. The window is known after the first turn; until then only the tokens are shown.
- The limits belong to the account: any chat's turn updates them everywhere.
- No folder or branch: a task's folder holds several repositories.

**Where the data comes from** (tried with Claude Code 2.1.355, undocumented)
- `set_model` and `apply_flag_settings {effortLevel}` switch a running process. `set_model` answers late: `get_settings` sent right after it still tells the old model.
- `get_settings`: `applied {model, effort}`. `get_context_usage`: `totalTokens`, `rawMaxTokens`; during a turn it is answered only at the end.
- `rate_limit_event`: `unifiedWindows` (share 0..1, Unix seconds) with every turn.
- Before any chat runs: a short `claude -p` asked `initialize` (models), `get_settings` (defaults), `get_usage` (percent, ISO time). No message is sent, so it costs nothing; hooks and MCP servers are off.

**Limits:** Claude Code answers with Sonnet when Haiku is chosen in Plan mode; the button shows the choice.

**Not here:** fast mode, the 7d limits of single models, cost, a default model in jirmux's settings.
