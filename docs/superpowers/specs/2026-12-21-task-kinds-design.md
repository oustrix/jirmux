# Task kinds on the board

## Why

Development and analytics tasks look the same on the board: the type is small grey text at the bottom of a card. The kind should be visible at a glance.

## Goals and non-goals

- Goal: each column is split into groups by kind, and cards are coloured by kind.
- Non-goals: backend changes, configurable kinds or colours, filters, the Planning tab.

## Approaches

- A. Stripe, tint and label on the card, order untouched.
- B. The same without the tint: calmer but weaker.
- **C. A plus groups inside a column** (the user's choice, from a mockup): the clearest separation. The cost: Jira's Rank order holds only within a group.

## Design

- Kinds: `dev`, `analytics`, `bug`, `other`; groups follow this order, empty ones are left out.
- Detection, case-insensitive: `[Аналитика]` or `[Analytics]` in the summary means analytics; otherwise the issue type decides: `Change task` is dev, `Process task` is analytics, `Bug` is bug, anything else is other.
- Card: a 4px stripe on the left, a light tint of the same colour, and a label before the key (`Dev`, `Analytics`, `Bug`, or the Jira type for other). The type leaves the bottom row, which now holds the priority only.
- Column: a coloured count per kind to the right of the total, and a coloured heading above each group (`Other` for the last one, as its types may be mixed).
- Task view: the same label in the header, before the key.
- Colours are blue, orange, red and grey, set separately for the light and dark themes. The label repeats the colour in text.
