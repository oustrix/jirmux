import { expect, it } from "vitest";
import { insertSaid, minutes } from "./voice";

it.each([
  ["", "", "said|"],
  ["Fix", "", "Fix said|"],
  ["Fix ", "it", "Fix said| it"],
  ["Fix (", ")", "Fix (said|)"],
  ["Fix\n", ", now", "Fix\nsaid|, now"],
])("keeps %j and %j apart from what was said", (before, after, expected) => {
  const { text, caret } = insertSaid(
    `${before}old${after}`,
    before.length,
    before.length + 3,
    "said",
  );
  expect(`${text.slice(0, caret)}|${text.slice(caret)}`).toBe(expected);
});

it("tells minutes and seconds", () => {
  expect([0, 65, 300].map(minutes)).toEqual(["0:00", "1:05", "5:00"]);
});
