import { expect, it } from "vitest";

import { emptyHistory, record, redo, undo, type History } from "./history";

it("undoes a drag at once, and redoes it", () => {
  let h: History<number> = emptyHistory;
  h = record(h, 0, "size", 1000);
  h = record(h, 1, "size", 1100);
  h = record(h, 2, "size", 1700);
  h = record(h, 3, "colour", 1750);
  expect(h.past).toEqual([0, 3]);
  const first = undo(h, 4);
  expect(first?.state).toBe(3);
  const second = first && undo(first.history, first.state);
  expect(second?.state).toBe(0);
  expect(second && undo(second.history, second.state)).toBeNull();
  const again = second && redo(second.history, second.state);
  expect(again?.state).toBe(3);
  // A new change forgets what was undone.
  expect(again && record(again.history, 3, "size", 9000).future).toEqual([]);
});
