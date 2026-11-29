// sideChatStarts.ts: one start per main thread at a time, and a started side chat holds the next one until its card arrives.
import { afterEach, expect, it } from "vitest";
import { clearSideChatStart, sideChatStartPending, startSideChat, useSideChatStarts, type SideChatCreated } from "./sideChatStarts";

afterEach(() => useSideChatStarts.setState({ byParent: {} }));

function deferred() {
  let resolve!: (value: SideChatCreated) => void;
  const promise = new Promise<SideChatCreated>((r) => { resolve = r; });
  return { promise, resolve };
}

it("sends one start per main thread while it is in flight and records the side chat it made", async () => {
  const answer = deferred();
  let calls = 0;
  const create = () => { calls += 1; return answer.promise; };
  expect(startSideChat("t-main", create)).toBe(true);
  expect(startSideChat("t-main", create)).toBe(false);
  expect(calls).toBe(1);
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "starting" });
  answer.resolve({ ok: true, threadId: "t-side" });
  await answer.promise;
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "started", threadId: "t-side" });
  clearSideChatStart("t-main");
  expect(useSideChatStarts.getState().byParent["t-main"]).toBeUndefined();
});

it("records a refusal, and a later start replaces it", async () => {
  const refused = deferred();
  startSideChat("t-main", () => refused.promise);
  refused.resolve({ ok: false, message: "Unarchive the main thread before opening a new side chat." });
  await refused.promise;
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "failed", message: "Unarchive the main thread before opening a new side chat." });
  const again = deferred();
  expect(startSideChat("t-main", () => again.promise)).toBe(true);
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "starting" });
});

it("holds the next side chat while one is starting or its card has not arrived", () => {
  expect(sideChatStartPending(undefined, {})).toBe(false);
  expect(sideChatStartPending({ state: "starting" }, {})).toBe(true);
  expect(sideChatStartPending({ state: "started", threadId: "t-side" }, {})).toBe(true);
  expect(sideChatStartPending({ state: "started", threadId: "t-side" }, { "t-side": { id: "t-side" } })).toBe(false);
  expect(sideChatStartPending({ state: "failed", message: "no" }, {})).toBe(false);
});
