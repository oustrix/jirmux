# Collapsing board columns

**Why:** finished tasks (Closed) distract on the board, but must stay one click away.

**Goals:** any column can be collapsed and expanded from its header; the choice survives restarts and new sprints.
**Non-goals:** hiding a column completely, a setting in Settings, collapsing anything by default, changes to Planning.

**Approaches**
- A. A 36 px vertical strip: least space, rotated text.
- B. A compact label as wide as its text.
- C. The header only, at the usual column width: neighbours do not move, the space stays taken. **Picked by the user from live mockups.**

**Design**
- The whole header is a button (`aria-expanded`) with a chevron left of the status: down when expanded, right when collapsed. Works from the keyboard.
- A collapsed column keeps its status, count and kind counts; the cards are not rendered.
- State: `localStorage`, key `jirmux.collapsedStatuses`, an array of status names. Bad or unavailable storage means everything is expanded. A status absent from the board stays remembered.
- Frontend only. Tests: storage helpers and the board.
