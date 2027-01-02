import assert from "node:assert/strict";
import { afterEach, it } from "node:test";
import type { WebContents } from "electron";
import { hasLeft, leavePopups, staysInPopups } from "./leavePopups.ts";

/** A popup by the answers of its frames. */
const popup = (id: number, frames: readonly (() => Promise<unknown>)[], asksPerson = true) => ({
  asksPerson: () => asksPerson,
  webContents: { id, isDestroyed: () => false, mainFrame: { framesInSubtree: frames.map((executeJavaScript) => ({ executeJavaScript })) } } as unknown as WebContents,
});
const yes = async () => true, no = async () => false, hangs = () => new Promise(() => {});
const asked: number[] = [];
const answers = (...stays: number[]) => async ({ id }: WebContents) => { asked.push(id); return !stays.includes(id); };
afterEach(staysInPopups);

it("asks about each popup with unsaved input once, and about all of them again after somebody stayed", async () => {
  const open = [popup(1, [no, yes]), popup(2, [no]), popup(3, [yes]), popup(4, [yes], false)];
  assert.deepEqual([await leavePopups(open, answers(3)), asked.splice(0), hasLeft(1)], [false, [1, 3], false]);
  assert.deepEqual([await leavePopups(open, answers()), asked.splice(0), [1, 2, 3, 4].map(hasLeft)], [true, [1, 3], [true, false, true, false]]);
  // An update looks twice before it goes.
  assert.deepEqual([await leavePopups(open, answers()), asked.splice(0)], [true, []]);
});

it("asks nobody in an automatic update, which waits for a popup with unsaved input", async () => {
  assert.deepEqual([await leavePopups([popup(1, [no]), popup(2, [yes])]), await leavePopups([popup(1, [no])])], [false, true]);
});

it("does not wait for good for a page that hangs or is gone", async (test) => {
  test.mock.timers.enable({ apis: ["setTimeout"] });
  const left = leavePopups([popup(1, [hangs]), popup(2, [() => Promise.reject(new Error("gone"))]), popup(3, [hangs, yes])], answers());
  await new Promise((turn) => setImmediate(turn));
  test.mock.timers.tick(1_000);
  assert.deepEqual([await left, asked.splice(0)], [true, [3]]);
});
