import assert from "node:assert/strict";
import { it } from "node:test";
import type { WebContents } from "electron";
import { createPopupLeave } from "./leavePopups.ts";

/** Each popup by the answers of its frames. */
function popups(answers: Record<number, readonly (() => Promise<unknown>)[]>, says: (id: number) => boolean) {
  const asked: number[] = [];
  const open = Object.entries(answers).map(([id, frames]) => ({
    id: Number(id), isDestroyed: () => false, mainFrame: { framesInSubtree: frames.map((executeJavaScript) => ({ executeJavaScript })) },
  })) as unknown as WebContents[];
  const leave = createPopupLeave({ popups: () => open, asksPerson: (id) => id !== 9, ask: async (id) => { asked.push(id); return says(id); } });
  return { leave, asked: () => asked.splice(0) };
}
const yes = async () => true, no = async () => false;

it("asks about each popup with unsaved input once, and about all of them again after somebody stayed", async () => {
  let stays = true;
  const { leave, asked } = popups({ 1: [no, yes], 2: [no], 3: [yes], 9: [yes] }, (id) => id !== 3 || !stays);
  assert.deepEqual([await leave.leave(true), asked(), leave.hasLeft(1)], [false, [1, 3], false]);
  stays = false;
  assert.deepEqual([await leave.leave(true), asked(), [1, 2, 3].map(leave.hasLeft)], [true, [1, 3], [true, false, true]]);
  // An update looks twice before it goes.
  assert.deepEqual([await leave.leave(true), asked()], [true, []]);
  leave.stay();
  assert.deepEqual([await leave.leave(true), asked()], [true, [1, 3]]);
});

it("asks nobody in an automatic update, which waits for a popup with unsaved input", async () => {
  const { leave, asked } = popups({ 1: [no], 2: [yes] }, () => true);
  assert.deepEqual([await leave.leave(false), asked(), leave.hasLeft(2)], [false, [], false]);
});

it("does not wait for good for a page that hangs or is gone", async (test) => {
  test.mock.timers.enable({ apis: ["setTimeout"] });
  const { leave, asked } = popups({ 1: [() => new Promise(() => {})], 2: [() => Promise.reject(new Error("gone"))], 3: [() => new Promise(() => {}), yes] }, () => true);
  const left = leave.leave(true);
  await new Promise((turn) => setImmediate(turn));
  test.mock.timers.tick(1_000);
  assert.deepEqual([await left, asked()], [true, [3]]);
});
