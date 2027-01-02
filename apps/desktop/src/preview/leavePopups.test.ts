import assert from "node:assert/strict";
import { afterEach, it } from "node:test";
import type { WebContents } from "electron";
import { hasLeft, leavePopups, staysInPopups, type Popup } from "./leavePopups.ts";

/** A popup by the answers of its frames. One that crashed has none. */
const popup = (id: number, frames: readonly (() => Promise<unknown>)[] | null, asksPerson = true) => ({
  asksPerson: () => asksPerson, reveal() {},
  webContents: {
    id, isDestroyed: () => closed.has(id),
    get mainFrame() { if (!frames) throw new Error("Render frame was disposed"); return { framesInSubtree: frames.map((executeJavaScript) => ({ executeJavaScript })) }; },
  } as unknown as WebContents,
});
const closed = new Set<number>();
const yes = async () => true, no = async () => false, hangs = () => new Promise(() => {});
const asked: number[] = [];
const answers = (...stays: number[]) => async ({ webContents: { id } }: Popup) => { asked.push(id); return !stays.includes(id); };
afterEach(() => { staysInPopups("quit"); staysInPopups("update"); });

it("asks about each popup with unsaved input once, and about all of them again after somebody stayed", async () => {
  const list = [popup(1, [no, yes]), popup(2, [no]), popup(3, [yes]), popup(4, [yes], false)], open = () => list;
  assert.deepEqual([await leavePopups("quit", open, answers(3)), asked.splice(0), hasLeft(1)], [false, [1, 3], false]);
  assert.deepEqual([await leavePopups("quit", open, answers()), asked.splice(0), [1, 2, 3, 4].map(hasLeft)], [true, [1, 3], [true, false, true, false]]);
  // An update looks twice before it goes.
  assert.deepEqual([await leavePopups("quit", open, answers()), asked.splice(0)], [true, []]);
});

it("does not stay for a popup that closes while its question is open, and asks for a quit and an update one after the other", async () => {
  const open = () => [popup(5, [yes]), popup(6, [yes])];
  const closes = async ({ webContents: { id } }: Popup) => { asked.push(id); if (id === 5) closed.add(id); return id !== 5; };
  assert.deepEqual([await Promise.all([leavePopups("quit", open, closes), leavePopups("update", open, answers())]), asked.splice(0)], [[true, true], [5, 6, 6]]);
});

it("asks nobody in an automatic update, which waits for a popup with unsaved input", async () => {
  assert.deepEqual([await leavePopups("quit", () => [popup(1, [no]), popup(2, [yes])]), await leavePopups("quit", () => [popup(1, [no])])], [false, true]);
  // Nor does it wait for somebody who was asked by a quit.
  const answer = Promise.withResolvers<boolean>(), open = () => [popup(3, [yes])], quit = leavePopups("quit", open, () => answer.promise);
  await new Promise((turn) => setImmediate(turn));
  assert.equal(await leavePopups("update", open), false);
  answer.resolve(true);
  assert.equal(await quit, true);
  // What was agreed to for the quit is no answer to an update, and an update that gives up leaves it alone.
  assert.equal(await leavePopups("update", open), false);
  assert.equal(hasLeft(3), true);
});

it("does not wait for good for a page that hangs or crashed", async (test) => {
  test.mock.timers.enable({ apis: ["setTimeout"] });
  const left = leavePopups("quit", () => [popup(1, [hangs]), popup(2, null), popup(3, [hangs, yes])], answers());
  await new Promise((turn) => setImmediate(turn));
  test.mock.timers.tick(1_000);
  assert.deepEqual([await left, asked.splice(0)], [true, [3]]);
});
