import { describe, expect, it } from "vitest";
import type { InboxFeed } from "@goat2/client";
import type { DecisionItem } from "@goat2/contracts-rs";
import type { CardChanges } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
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

describe("the dock badge with Only my agents", () => {
  const approval = { kind: "approval", summary: "run" } as ThreadCard["needsYou"];
  const item = (threadId: string, machine?: { nodeId: string; name: string }): DecisionItem =>
    ({ counted: true, from: { threadId }, dock: { threadId, requestId: "r-" + threadId }, ...(machine ? { machine } : {}) }) as unknown as DecisionItem;
  const profile = (botId: string, extra: Partial<BotProfile> = {}) => ({ botId, name: botId, sessionThreadId: botId, trustOrigin: "local_owner", ...extra }) as BotProfile;
  const parentOf = (threadId: string) => ({ threadId }) as ThreadCard["parent"];
  const machine = { nodeId: "node-2", name: "Studio" };

  function badge(scope: "all" | "owned_only", options: { readonly inbox?: boolean } = {}) {
    const cards: Record<string, ThreadCard> = {
      own: card("own", { openAsks: 1, needsYou: approval }),
      mine: card("mine", { kind: "bot", botId: "mine" as ThreadCard["botId"] }),
      work: card("work", { parent: parentOf("mine"), openAsks: 2, needsYou: approval }),
      shared: card("shared", { kind: "bot", botId: "shared" as ThreadCard["botId"], openAsks: 1, needsYou: approval }),
      // Another machine's thread with the id of one of the person's own here.
      [threadKey("own", machine)]: card("own", { machine, openAsks: 4, needsYou: approval } as Partial<ThreadCard>),
      remote: card("remote", { machine, openAsks: 1, needsYou: approval } as Partial<ThreadCard>),
    };
    let bots: Record<string, BotProfile> = { mine: profile("mine"), shared: profile("shared", { trustOrigin: "organization" }) };
    let wakeCards: ((changes: CardChanges) => void) | null = null;
    let inboxListener: ((feed: InboxFeed) => void) | null = null;
    const scopeListeners = new Set<() => void>();
    let current = scope;
    const published: number[] = [];
    const stop = watchNeedsYouCount(
      {
        getSnapshot: () => ({ connection: "open", state: { cards, bots, cardsCaughtUp: true } }),
        watchCards: (fn: (changes: CardChanges) => void) => { wakeCards = fn; return () => { wakeCards = null; }; },
        ...(options.inbox ? { watchInbox: (fn: (feed: InboxFeed) => void) => { inboxListener = fn; return () => { inboxListener = null; }; } } : {}),
      },
      (n) => published.push(n),
      { get: () => current, subscribe: (listener) => { scopeListeners.add(listener); return () => scopeListeners.delete(listener); } },
    );
    return {
      published,
      last: () => published.at(-1),
      wake: (ids?: string[]) => wakeCards!(ids ? { all: false, ids: new Set(ids) } : { all: true, ids: new Set() }),
      inbox: (feed: Partial<InboxFeed>) => inboxListener!({ loaded: true, items: [], unavailable: null, ...feed } as InboxFeed),
      setScope: (next: "all" | "owned_only") => { current = next; for (const listener of scopeListeners) listener(); },
      setBots: (next: Record<string, BotProfile>) => { bots = next; },
      setCard: (next: ThreadCard) => { cards[next.id] = next; },
      scopeListeners,
      stop,
    };
  }

  it("counts only the person's own threads and bots before the inbox loads, and recounts when the choice changes", () => {
    const b = badge("owned_only");
    b.wake();
    expect(b.last()).toBe(3);
    b.setScope("all");
    expect(b.last()).toBe(9);
    b.setScope("owned_only");
    expect(b.last()).toBe(3);
    b.stop();
    expect(b.scopeListeners.size).toBe(0);
  });

  it("counts the inbox's own items only, a card it could not read by the same rule, and never another machine's", () => {
    const b = badge("owned_only", { inbox: true });
    b.wake();
    b.inbox({ items: [item("own"), item("work"), item("shared"), item("remote", machine)] });
    expect(b.last()).toBe(2);
    b.inbox({ items: [item("own")], unreadable: { threadIds: ["work", "shared"], total: 2 } } as Partial<InboxFeed>);
    expect(b.last()).toBe(3);
    b.setScope("all");
    expect(b.last()).toBe(1 + 2 + 1 + 1 + 4);
    b.stop();
  });

  it("follows a parent bot that stops being the person's, though the waiting child's card did not change", () => {
    const b = badge("owned_only");
    b.wake();
    b.setBots({ mine: profile("mine", { archivedAt: "2026-11-29T01:00:00Z" }), shared: profile("shared", { trustOrigin: "organization" }) });
    b.wake(["mine"]);
    expect(b.last()).toBe(1);
    // An incremental card change keeps the rule.
    b.setCard(card("own", { openAsks: 3, needsYou: approval }));
    b.wake(["own"]);
    expect(b.last()).toBe(3);
    b.stop();
  });

  it("publishes nothing on a choice made while the cards are not live", () => {
    const published: number[] = [];
    let changed = () => {};
    let choice: "all" | "owned_only" = "owned_only";
    const stop = watchNeedsYouCount(
      { getSnapshot: () => ({ connection: "closed", state: { cards: {}, bots: {}, cardsCaughtUp: false } }), watchCards: () => () => undefined },
      (n) => published.push(n),
      { get: () => choice, subscribe: (listener) => { changed = listener; return () => undefined; } },
    );
    choice = "all";
    changed();
    expect(published).toEqual([]);
    stop();
  });
});
