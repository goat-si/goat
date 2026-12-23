// The always-mounted readers of the whole card map: they are asked on every host change, streamed text included, so they may
// read every card only when a card changed.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { InboxFeed } from "@goat2/client";
import { watchRemoteBrowserTabs } from "../browser/remoteBrowserTabs.ts";
import { selectInboxCards } from "../inbox/inboxCards.ts";
import { needsYouTotal } from "../requests/inboxCountFeed.ts";
import { blankCard } from "./fakeHost.ts";
import { emptyThread, type ThreadView } from "./store.ts";
import type { ThreadCard } from "./wire.ts";

afterEach(() => vi.restoreAllMocks());

function countedCards(count: number, patch: (n: number) => Partial<ThreadCard> = () => ({})) {
  const seen = { enumerations: 0 };
  const cards: Record<string, ThreadCard> = {};
  for (let n = 0; n < count; n++) {
    const id = "t" + n;
    cards[id] = { ...blankCard(id, "thread", id, "2026-12-23T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/w" }), ...patch(n) };
  }
  const watch = (target: Record<string, ThreadCard>) =>
    new Proxy(target, { ownKeys: (own) => { seen.enumerations++; return Reflect.ownKeys(own); } });
  return { seen, cards, watch };
}

const asking = (n: number): Partial<ThreadCard> => (n === 7 ? { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] } : {});

describe("readers of every card", () => {
  it("counts what needs the person once per card map and inbox", () => {
    const { seen, cards, watch } = countedCards(3_347, asking);
    const map = watch(cards);
    const feed = { loaded: true, items: [] } as unknown as InboxFeed;
    expect(needsYouTotal(map, null)).toBe(1);
    for (let n = 0; n < 60; n++) needsYouTotal(map, null);
    expect(seen.enumerations).toBe(1);
    needsYouTotal(map, feed);
    expect(seen.enumerations).toBe(2);
    expect(needsYouTotal(watch({ ...cards, t8: { ...cards.t8!, ...asking(7) } }), null)).toBe(2);
  });

  it("selects the inbox's cards once per card map", () => {
    const { seen, cards, watch } = countedCards(3_347, asking);
    const map = watch(cards);
    const first = selectInboxCards(map);
    expect(Object.keys(first)).toEqual(["t7"]);
    for (let n = 0; n < 60; n++) expect(selectInboxCards(map)).toBe(first);
    expect(seen.enumerations).toBe(1);
    expect(selectInboxCards(watch({ ...cards, t7: { ...cards.t7!, status: "idle", openAsks: 0, needsYou: null } }))).toEqual({});
  });

  it("looks for remote browser tabs in the threads held here, never through every card", () => {
    const { seen, cards, watch } = countedCards(3_347, (n) => (n === 5 ? { activeRunId: "r", machine: { nodeId: "m1", name: "Studio" } } : {}));
    const map = watch(cards);
    let threads: Record<string, ThreadView> = { t5: emptyThread("t5", null) };
    let wake = () => {};
    const stop = watchRemoteBrowserTabs({
      getSnapshot: () => ({ state: { cards: map, threads } }),
      subscribe: (cb: () => void) => { wake = cb; return () => {}; },
    } as never);
    for (let n = 0; n < 60; n++) {
      threads = { ...threads, t5: { ...threads.t5!, streaming: { m: "x".repeat(n) } } };
      wake();
    }
    expect(seen.enumerations).toBe(0);
    stop();
  });
});
