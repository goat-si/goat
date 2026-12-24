import { describe, expect, it } from "vitest";
import type { ThreadCleanupItem, ThreadCleanupResult } from "@goat2/contracts-rs";
import { chosenThreads, createThreadCleanup, heldThreads } from "./threadCleanup.ts";
import { hasThreadsBelow } from "./threadCleanupStore.ts";

const item = (threadId: string, parentThreadId: string, state = "deletable"): ThreadCleanupItem =>
  ({ threadId, parentThreadId, title: "Work " + threadId, seq: 7, state }) as ThreadCleanupItem;
const answer = (items: ThreadCleanupItem[], more: Partial<ThreadCleanupResult> = {}) =>
  ({ ok: true, value: { threadCleanup: { threadId: "top", items, recoverable: true, ...more } } });

/** Answers in order; a function runs when its request arrives. */
function client(answers: readonly (object | (() => object))[]) {
  const sent: { cursor?: string; includeUnsaved?: boolean; threads?: { threadId: string; seq: number }[]; machine?: unknown }[] = [];
  const queue = [...answers];
  return {
    sent,
    named: () => sent.filter((frame) => frame.threads).map((frame) => frame.threads!.map((thread) => thread.threadId).join() + (frame.includeUnsaved ? " unsaved" : "")),
    command: async (body: object) => {
      sent.push(body);
      const next = queue.shift();
      if (next === undefined) throw new Error("no answer left");
      return (typeof next === "function" ? next() : next) as never;
    },
  };
}
const parent = { id: "top", title: "Top" } as never;

describe("choosing finished threads", () => {
  it("reads every page and chooses what can go, never unsaved work", async () => {
    const host = client([answer([item("a", "top")], { nextCursor: "a" as never }), answer([item("b", "c", "unsaved"), item("c", "top")])]);
    const cleanup = createThreadCleanup(host, parent);
    await cleanup.check();
    expect(host.sent[1]).toMatchObject({ type: "delete_finished_threads", threadId: "top", cursor: "a" });
    const state = cleanup.get();
    expect(state.phase).toBe("ready");
    expect([...state.picked]).toEqual(["a", "c"]);
    // c stays while b below it does.
    expect(chosenThreads(state).map((row) => row.threadId)).toEqual(["a"]);
    expect(heldThreads(state).has("c")).toBe(true);
    cleanup.pick(["b"], true);
    expect(chosenThreads(cleanup.get()).map((row) => row.threadId)).toEqual(["a", "b", "c"]);
  });

  it("cannot choose unsaved work where nothing can be restored", async () => {
    const cleanup = createThreadCleanup(client([answer([item("a", "top", "unsaved")], { recoverable: false })]), parent);
    await cleanup.check();
    cleanup.pick(["a"], true);
    expect(chosenThreads(cleanup.get())).toEqual([]);
  });

  it("says why nothing was read", async () => {
    const cleanup = createThreadCleanup(client([{ ok: false, error: { message: "Update GOAT 2 there." } }]), parent);
    await cleanup.check();
    expect(cleanup.get()).toMatchObject({ phase: "failed", error: "Update GOAT 2 there." });
  });
});

describe("deleting them", () => {
  it("asks for unsaved ones apart, goes on after a failure and sends unreached ones again", async () => {
    const host = client([
      answer([item("a", "top"), item("b", "top", "unsaved"), item("c", "top"), item("d", "top")]),
      answer([item("a", "top", "failed")]),
      answer([item("b", "top", "deleted")]),
      answer([item("c", "top", "deleted"), item("d", "top", "not_reached")]),
      answer([item("d", "top", "deleted")]),
    ]);
    const cleanup = createThreadCleanup(host, parent);
    await cleanup.check();
    cleanup.pick(["b"], true);
    await cleanup.start();
    expect(host.named()).toEqual(["a", "b unsaved", "c,d", "d"]);
    expect(cleanup.get()).toMatchObject({ phase: "done", reached: 4, error: null });
    expect(cleanup.get().items.map((row) => row.state)).toEqual(["failed", "deleted", "deleted", "deleted"]);
  });

  it("sends the same threads again when an answer was lost, and gives up after three", async () => {
    const lost = { ok: false, error: { message: "No answer from the host yet." } };
    const once = client([answer([item("a", "top")]), lost, answer([item("a", "top", "deleted")])]);
    const cleanup = createThreadCleanup(once, parent);
    await cleanup.check();
    await cleanup.start();
    expect(once.named()).toEqual(["a", "a"]);
    expect(cleanup.get()).toMatchObject({ phase: "done", error: null });

    const never = client([answer([item("a", "top")]), lost, lost, lost]);
    const other = createThreadCleanup(never, parent);
    await other.check();
    await other.start();
    expect(other.get()).toMatchObject({ phase: "done", reached: 0, error: "No answer from the host yet." });
  });

  it("stops after the request under way", async () => {
    const many = Array.from({ length: 45 }, (_, i) => item("t" + i, "top"));
    const host = client([answer(many), () => {
      cleanup.stop();
      return answer(many.slice(0, 20).map((row) => ({ ...row, state: "deleted" }) as ThreadCleanupItem));
    }]);
    const cleanup = createThreadCleanup(host, parent);
    await cleanup.check();
    await cleanup.start();
    expect(cleanup.get()).toMatchObject({ phase: "done", reached: 20 });
    expect(chosenThreads(cleanup.get())).toHaveLength(25);
  });

  it("names the machine of a remote thread", async () => {
    const host = client([answer([])]);
    await createThreadCleanup(host, { id: "top", title: "Top", machine: { nodeId: "mini", name: "Mini" } } as never).check();
    expect(host.sent[0]?.machine).toEqual({ nodeId: "mini", name: "Mini" });
  });
});

it("offers the cleanup only on a thread that owns others on its machine", () => {
  const top = { id: "top", parent: null, launchedBy: null };
  const has = (other: object, card: object = top) => hasThreadsBelow(card as never, { a: { id: "a", parent: null, launchedBy: null, ...other } as never });
  expect(has({})).toBe(false);
  expect(has({ parent: { threadId: "top" } })).toBe(true);
  expect(has({ launchedBy: { threadId: "top", environmentId: null } })).toBe(true);
  expect(has({ launchedBy: { threadId: "top", environmentId: "mini" } })).toBe(false);
  expect(has({ parent: { threadId: "top" }, machine: { nodeId: "mini" } })).toBe(false);
  expect(has({ parent: { threadId: "top" }, machine: { nodeId: "mini" } }, { ...top, machine: { nodeId: "mini" } })).toBe(true);
  // Archived threads are not loaded: the host's own count says they are there.
  expect(has({}, { ...top, children: { running: 0, total: 2 } })).toBe(true);
});
