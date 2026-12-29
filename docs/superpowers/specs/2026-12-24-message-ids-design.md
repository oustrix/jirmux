# Ids for messages and turns (part 5b, first step)

Why: the engine guesses which turn read what (`told`, `sent`, `overtaken`, `cut`). A turn that
ends just as its agent is told a new solution passes for the turn that read it: Ready for the old one.

Approaches: (a) ids and turn numbers from the chat manager [chosen]; (b) wait before sending until the
channel is empty: does not close the race; (c) tell every turn's end apart, no joined ends: Ready would flicker.

Manager
- `Chat.turn`: number of the turn that runs, or of the next one; grows when its end is told. Joined turns are one.
- `send_to_agent -> Sent { message, turn }`; `stop -> turn`: the last one, begun or awaited; the engine knows whether it has applied its end (`StepRun.ended`).
- An end that names `waiting` promises a turn; if it never starts, its end is told all the same (`Chat.promised`).
- `turn_started(chat, turn)`; `TurnEnd { turn, answers: [{ text, read }], waiting, .. }`.

Engine
- `letters: [{ id, turn, what }]` in place of `told`, `sent`; `stopping: Option<turn>` in place of `cut`.
- At the end of turn n every letter of a turn <= n is settled: waiting -> turn n+1; read by a good end -> what it
  said is not owed; else owed again. Later letters are left alone.
- `tell` sends only what is not on its way. Owing a thing again takes it out of older letters.
- A good end with news on its way is not the last word: the step works on.
- The last block counts, but none from before the answer that read news.

Not here: joined ends stay in the manager; which fields leave run.json is the next step.
