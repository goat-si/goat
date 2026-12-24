import { expect, test, vi } from "vitest";
import { peekCloudRead, watchCloudRead } from "./cloudReads.ts";

/** The store settles in microtasks, so a few turns of their queue are enough. */
const settled = async () => { for (let turn = 0; turn < 5; turn += 1) await Promise.resolve(); };

test("one read serves every watcher of a key, also across a watcher that leaves and comes back at once", async () => {
  const owner = {};
  const read = vi.fn(() => Promise.resolve("answer"));
  const heard = vi.fn();
  const stop = watchCloudRead(owner, "a", read, heard);
  const stopOther = watchCloudRead(owner, "a", read, () => {});
  stop();
  stopOther();
  const stopAgain = watchCloudRead(owner, "a", read, heard);
  expect(peekCloudRead(owner, "a")).toEqual({ done: false });
  await settled();
  expect(read).toHaveBeenCalledTimes(1);
  expect(heard).toHaveBeenCalledTimes(1);
  expect(peekCloudRead(owner, "a")).toEqual({ done: true, value: "answer", error: null });
  stopAgain();
});

test("an answer nobody shows is forgotten, so the next watcher reads again, and keys and owners stay apart", async () => {
  const owner = {};
  const read = vi.fn(() => Promise.resolve(1));
  watchCloudRead(owner, "a", read, () => {})();
  await settled();
  expect(peekCloudRead(owner, "a")).toEqual({ done: false });
  const stops = [watchCloudRead(owner, "a", read, () => {}), watchCloudRead(owner, "b", read, () => {}), watchCloudRead({}, "a", read, () => {})];
  expect(read).toHaveBeenCalledTimes(4);
  for (const stop of stops) stop();
});

test("a failed read settles with its error", async () => {
  const owner = {};
  const error = new Error("no folder");
  const stop = watchCloudRead(owner, "a", () => Promise.reject(error), () => {});
  await settled();
  expect(peekCloudRead(owner, "a")).toEqual({ done: true, value: null, error });
  stop();
});
