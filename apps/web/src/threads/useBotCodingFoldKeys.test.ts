// @vitest-environment jsdom
// The fold membership store (useBotCodingFoldKeys.ts): the hold between turns, and nothing left behind when the last
// reader leaves.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { botCodingFoldKeysStore } from "./useBotCodingFoldKeys.ts";

function card(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return { id, kind: "user", title: id, projectId: null, botId: null, parent: null, botWorkKind: "coding", archivedAt: null, ...extra } as ThreadCard;
}
function fakeClient() {
  let snapshot = { fromCache: false, state: { cards: {} as Record<string, ThreadCard>, cardsCaughtUp: true, machinesReplaying: [] as string[] } };
  const listeners = new Set<() => void>();
  return {
    getSnapshot: () => snapshot as never,
    subscribe: (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
    set(cards: ThreadCard[]) {
      snapshot = { ...snapshot, state: { ...snapshot.state, cards: Object.fromEntries(cards.map((c) => [c.id, c])) } };
      for (const cb of listeners) cb();
    },
  };
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe("botCodingFoldKeysStore", () => {
  it("holds a thread whose run ended, then lets it go", () => {
    const client = fakeClient();
    const store = botCodingFoldKeysStore(client, 1000);
    const stop = store.subscribe(() => {});
    client.set([card("a", { activeRunId: "r1" })]);
    client.set([card("a")]);
    expect([...store.get()]).toEqual(["a"]);
    vi.advanceTimersByTime(1000);
    expect([...store.get()]).toEqual([]);
    stop();
  });

  it("forgets a hold when its last reader leaves, so a remount does not keep an idle thread in the fold", () => {
    const client = fakeClient();
    const store = botCodingFoldKeysStore(client, 1000);
    const stop = store.subscribe(() => {});
    client.set([card("a", { activeRunId: "r1" })]);
    client.set([card("a")]);
    expect(store.get().has("a")).toBe(true);
    stop();
    const again = store.subscribe(() => {});
    expect(store.get().has("a")).toBe(false);
    vi.advanceTimersByTime(5000);
    expect(store.get().has("a")).toBe(false);
    again();
  });

  it("drops a held thread at once when it is archived or removed", () => {
    const client = fakeClient();
    const store = botCodingFoldKeysStore(client, 1000);
    const stop = store.subscribe(() => {});
    client.set([card("a", { activeRunId: "r1" }), card("b", { activeRunId: "r2" })]);
    client.set([card("a", { archivedAt: "2026-12-06T00:00:00Z" }), card("b")]);
    expect([...store.get()]).toEqual(["b"]);
    client.set([]);
    expect([...store.get()]).toEqual([]);
    stop();
  });
});
