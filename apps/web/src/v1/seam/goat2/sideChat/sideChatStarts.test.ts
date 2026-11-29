// sideChatStarts.ts: one start per main thread at a time, kept outside the tab, and when a start stops holding.
import { afterEach, expect, it } from "vitest";
import { clearSideChatStart, currentSideChatStart, startSideChat, useSideChatStarts, type SideChatCreated } from "./sideChatStarts";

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
  startSideChat("t-main", create, () => null);
  startSideChat("t-main", create, () => null);
  expect(calls).toBe(1);
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "starting" });
  answer.resolve({ ok: true, threadId: "t-side" });
  await answer.promise;
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({ state: "started", threadId: "t-side" });
  clearSideChatStart("t-main");
  expect(useSideChatStarts.getState().byParent["t-main"]).toBeUndefined();
});

it("records a refusal with the main thread's archive stamp at answer time", async () => {
  const answer = deferred();
  let archivedAt: string | null = null;
  startSideChat("t-main", () => answer.promise, () => archivedAt);
  archivedAt = "2026-11-29T10:00:00Z";
  answer.resolve({ ok: false, message: "Unarchive the main thread before opening a new side chat." });
  await answer.promise;
  expect(useSideChatStarts.getState().byParent["t-main"]).toEqual({
    state: "failed", message: "Unarchive the main thread before opening a new side chat.", parentArchivedAt: "2026-11-29T10:00:00Z",
  });
});

it("a started side chat stops holding once it is archived", () => {
  const started = { state: "started", threadId: "t-side" } as const;
  const parent = { id: "t-main", archivedAt: null };
  expect(currentSideChatStart(started, parent, {})).toBe(started);
  expect(currentSideChatStart(started, parent, { "t-side": { sideChatOf: "t-main", archivedAt: null } })).toBe(started);
  expect(currentSideChatStart(started, parent, { "t-side": { sideChatOf: "t-main", archivedAt: "x" } })).toBeNull();
});

it("a refusal holds under the archive it was refused under, and waits for side chats the unarchive releases", () => {
  const stamp = "2026-11-29T10:00:00Z";
  const refused = { state: "failed", message: "refused", parentArchivedAt: stamp } as const;
  expect(currentSideChatStart(refused, { id: "t-main", archivedAt: stamp }, {})).toBe(refused);
  // Unarchived, a side chat archived with the main thread has not come back yet: wait for it.
  expect(currentSideChatStart(refused, { id: "t-main", archivedAt: null }, { "t-side": { sideChatOf: "t-main", archivedAt: stamp } }))
    .toEqual({ state: "starting" });
  // Unarchived with nothing coming back: start again.
  expect(currentSideChatStart(refused, { id: "t-main", archivedAt: null }, { "t-side": { sideChatOf: "t-main", archivedAt: "other" } })).toBeNull();
  // Any other refusal holds until Try again.
  const other = { state: "failed", message: "boom", parentArchivedAt: null } as const;
  expect(currentSideChatStart(other, { id: "t-main", archivedAt: null }, {})).toBe(other);
});
