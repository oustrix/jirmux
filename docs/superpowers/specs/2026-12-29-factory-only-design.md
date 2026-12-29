# Only the factory: design

Approved by the user on 2026-12-29.

## Intent

The user wants to work in the app only with the factory. Today a task can also go
through the pipeline without it, and the two ways sit side by side. After this there is
one way: a task goes to the factory by the user's click.

## Goals

- One action, To factory, takes a task on. Without it no code is written.
- The Architect still prepares solutions ahead, by the same setting, and calls nobody.
- Every task approved from now on has the loop of fixes.

## Non-goals

- The engine, the files (`~/.jirmux/pipeline`, `pipeline.toml`), commands and names in
  the code keep "pipeline".
- Ordinary chats, push, pull requests and the setting of the automatic start stay.
- Anti-goal: code written for a task the user has not clicked.

## Approaches

1. **Keep the engine, take the fork away (chosen).** The state "not handed over" stays
   only as a prepared solution that waits for the click.
2. Hide the buttons only: an approval by hand would still leave the loop off.
3. Remove the state from the engine: a prepared solution would have nowhere to wait.

## Design

- To factory on a board card: the rule decides, as today.
- To factory in the tab while there is no solution to approve: the same; it takes the
  place of Start and starts the Architect when it has not worked.
- To factory in the tab with the solution on screen: one button in place of Approve and
  To factory. It approves with the options and worktrees chosen on the card, and hands
  the task over with the loop on.
- After the hand-over, a solution the rule did not accept keeps Approve on its card.
- Start and Take out of factory go. Pause, Stop, Close and Start over stay.
- "Pipeline" becomes "Factory" in the texts of the UI, backend errors included.
- A `run.json` that cannot be read: To factory in the tab begins anew and sets the file
  aside (`run.bad`); on the board it still sends the user to the tab.
- A task approved earlier without a hand-over goes on as it was: its findings are the
  user's.
