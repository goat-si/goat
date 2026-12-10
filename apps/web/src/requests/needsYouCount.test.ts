import { describe, expect, it } from "vitest";
import type { InboxFeed } from "@goat2/client";
import type { DecisionItem } from "@goat2/contracts-rs";
import type { CardChanges } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { watchNeedsYouCount } from "../notifications/needsYouBadge.ts";
import { needsYouCount } from "./needsYouCount.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, "2026-11-29T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "~" }),
  ...patch,
});

describe("needsYouCount (docs/structure/71)", () => {
  it("counts every open ask, a child's approval and sign-in included while its parent is running", () => {
    const parent = card("p", { kind: "bot", status: "running" });
    const approval = card("a", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "approval", summary: "run" } as ThreadCard["needsYou"] });
    const signin = card("s", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "signin", summary: "sign in" } as ThreadCard["needsYou"] });
    expect(needsYouCount([parent, approval, signin])).toBe(2);
  });
  it("keeps an archived thread's open asks", () => {
    expect(needsYouCount([card("x", { archivedAt: "2026-11-29T01:00:00Z", openAsks: 2 })])).toBe(2);
  });
  it("counts open resends on top of the asks (card.openResends), and a waiting card without counts as one", () => {
    expect(needsYouCount([card("r", { openAsks: 1, openResends: 1, needsYou: { kind: "resend", summary: "resend?" } as ThreadCard["needsYou"] })])).toBe(2);
    // Two resends where the card's newest request is a question: both still count (the card showed only its newest before).
    expect(needsYouCount([card("q", { openAsks: 1, openResends: 2, needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] })])).toBe(3);
    expect(needsYouCount([card("o", { needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] })])).toBe(1);
    expect(needsYouCount([card("w", { status: "needs_you" })])).toBe(1);
  });
  it("never counts a usage limit (docs/structure/71 §1: the needs-you strip only)", () => {
    expect(needsYouCount([card("u", { status: "needs_you", needsYou: { kind: "usage_limit", summary: "Limit reached" } as ThreadCard["needsYou"] })])).toBe(0);
  });
});

describe("needsYouCount with the host's person inbox (N-0)", () => {
  const approval = { kind: "approval", summary: "run" } as ThreadCard["needsYou"];
  const item = (threadId: string, counted: boolean, machine?: { nodeId: string; name: string }): DecisionItem =>
    ({ counted, from: { threadId }, dock: { threadId, requestId: "r-" + threadId }, ...(machine ? { machine } : {}) }) as unknown as DecisionItem;
  const parent = card("p", { kind: "bot", status: "running" });
  const child = card("c", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: approval });
  const own = card("o", { openAsks: 1, needsYou: approval });

  it("leaves out a child's ask the host routed to its parent once the inbox has loaded", () => {
    const feed = { loaded: true, items: [item("c", false), item("o", true)] };
    expect(needsYouCount([parent, child, own])).toBe(2);
    expect(needsYouCount([parent, child, own], { loaded: false, items: [] })).toBe(2);
    expect(needsYouCount([parent, child, own], feed)).toBe(1);
  });

  it("counts a remote machine's waiting card from the card, listed or not (the host lists it as one item)", () => {
    const machine = { nodeId: "node-2", name: "Studio" };
    const remote = card("r", { machine, openAsks: 2, needsYou: approval } as Partial<ThreadCard>);
    expect(needsYouCount([child, own, remote], { loaded: true, items: [item("c", false), item("o", true)] })).toBe(3);
    expect(needsYouCount([child, own, remote], { loaded: true, items: [item("c", false), item("o", true), item("r", true, machine)] })).toBe(3);
  });

  it("keeps the card count of a local thread the inbox could not read", () => {
    const damaged = card("d", { openAsks: 2, needsYou: approval });
    const items = [item("c", false), item("o", true)];
    expect(needsYouCount([child, own, damaged], { loaded: true, items })).toBe(1);
    expect(needsYouCount([child, own, damaged], { loaded: true, items, unreadable: { threadIds: ["d"], total: 1 } })).toBe(3);
    // A cut list: every local thread the inbox does not list may be unreadable.
    expect(needsYouCount([child, own, damaged], { loaded: true, items, unreadable: { threadIds: [], total: 1 } })).toBe(3);
  });

  it("moves the dock badge with the inbox, and stops watching both feeds when disposed", () => {
    let inboxListener: ((feed: InboxFeed) => void) | null = null;
    let wakeCards: ((changes: CardChanges) => void) | null = null;
    const cards: Record<string, ThreadCard> = { p: parent, c: child, o: own };
    const source = {
      getSnapshot: () => ({ connection: "open", state: { cards, cardsCaughtUp: true } }),
      watchCards: (fn: (changes: CardChanges) => void) => { wakeCards = fn; return () => { wakeCards = null; }; },
      watchInbox: (fn: (feed: InboxFeed) => void) => { inboxListener = fn; return () => { inboxListener = null; }; },
    };
    const published: number[] = [];
    const stop = watchNeedsYouCount(source, (n) => published.push(n));
    wakeCards!({ all: true, ids: new Set() });
    expect(published.at(-1)).toBe(2);
    inboxListener!({ loaded: true, items: [item("c", false), item("o", true)], unavailable: null });
    expect(published.at(-1)).toBe(1);
    // A card change after the inbox loaded counts from the inbox too.
    cards.c = { ...child, openAsks: 2 };
    wakeCards!({ all: false, ids: new Set(["c"]) });
    expect(published.at(-1)).toBe(1);
    stop();
    expect(inboxListener).toBeNull();
    expect(wakeCards).toBeNull();
  });

  it("counts a demo client's cards and never subscribes to the demo host's empty inbox", () => {
    let inboxSubscribed = 0;
    let wakeCards: ((changes: CardChanges) => void) | null = null;
    const cards: Record<string, ThreadCard> = { p: parent, c: child, o: own };
    const source = {
      getSnapshot: () => ({ connection: "open", demo: "notifications-modes", state: { cards, cardsCaughtUp: true } }),
      watchCards: (fn: (changes: CardChanges) => void) => { wakeCards = fn; return () => { wakeCards = null; }; },
      // The demo host answers SubscribeInbox with a loaded, empty list (fake-host/dispatch.ts).
      watchInbox: (fn: (feed: InboxFeed) => void) => {
        inboxSubscribed += 1;
        fn({ loaded: true, items: [], unavailable: null });
        return () => undefined;
      },
    };
    const published: number[] = [];
    const stop = watchNeedsYouCount(source, (n) => published.push(n));
    wakeCards!({ all: true, ids: new Set() });
    expect(inboxSubscribed).toBe(0);
    expect(published.at(-1)).toBe(2);
    stop();
  });
});
