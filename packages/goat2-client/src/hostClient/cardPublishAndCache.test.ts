import { describe, expect, it, vi } from "vitest";
import { changedCardKeys } from "../cardSync.ts";
import { CARD_PUBLISH_MS } from "../clientSharedTypes.ts";
import { card, setup } from "./coreSetup.test-utils.ts";

describe("P0-1 / P0-2 card publish throttling, pure getSnapshot, and background thread_caught_up cache skip", () => {
  it("coalesces card writes to CARD_PUBLISH_MS = 150 without flushing on 16ms rAF or streaming getSnapshot()", () => {
    expect(CARD_PUBLISH_MS).toBe(150);
    const { client, sent, timers, deliver, flushRaf } = setup({ raf: true });
    const subId = client.getSnapshot().state.cardsSubId;
    client.watchThread("t1");
    const tSub = sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    deliver({ type: "card_changed", subId, card: { ...card("t1"), title: "v0", cardSeq: 1 } });
    deliver({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 1 } });
    flushRaf();

    const cardsBefore = client.getSnapshot().state.cards;
    const cardWakes = vi.fn();
    client.subscribeCards(cardWakes);

    // Emit card update + streaming delta; rAF streaming + getSnapshot() MUST NOT publish cardDraft early.
    deliver({ type: "card_changed", subId, card: { ...card("t1"), title: "v1", cardSeq: 2 } });
    deliver({ type: "text_append", subId: tSub.subId, threadId: "t1", itemId: "m1", offset: 0, text: "hello", streamKind: "assistant_text" });
    flushRaf();
    expect(cardWakes).toHaveBeenCalledTimes(0);
    expect(client.getSnapshot().state.cards).toBe(cardsBefore);
    expect(client.getSnapshot().state.cards["t1"]?.title).toBe("v0");
    expect(client.getSnapshot().state.threads["t1"]?.streaming["m1"]).toBe("hello");

    // Second card update inside the 150ms window coalesces into the same draft.
    deliver({ type: "card_changed", subId, card: { ...card("t1"), title: "v2", cardSeq: 3 } });
    const publishTimer = timers.findLast((t) => t.ms === CARD_PUBLISH_MS && !t.cleared);
    expect(publishTimer).toBeDefined();
    publishTimer!.cleared = true;
    publishTimer!.run();
    flushRaf();
    expect(cardWakes).toHaveBeenCalledTimes(1);
    expect(client.getSnapshot().state.cards["t1"]?.title).toBe("v2");
    // Earlier snapshot map stayed immutable.
    expect(cardsBefore["t1"]?.title).toBe("v0");
  });

  it("skips saveCache on hidden-window thread_caught_up and uses saveCacheLazily after initial sync when visible", () => {
    const save = vi.fn();
    const saveLazily = vi.fn();
    const hiddenWorld = setup({ hidden: true, cache: { load: () => null, save, saveLazily } });
    hiddenWorld.client.watchThread("t1");
    const hSub = hiddenWorld.sent.find((f) => f.type === "subscribe_thread") as { subId: string };
    hiddenWorld.deliver({ type: "thread_caught_up", subId: hSub.subId, threadId: "t1", cursor: { epoch: "e1", seq: 1 } });
    expect(save).toHaveBeenCalledTimes(0);
    expect(saveLazily).toHaveBeenCalledTimes(0);

    const visibleWorld = setup({ hidden: false, cache: { load: () => null, save, saveLazily } });
    const cSub = visibleWorld.client.getSnapshot().state.cardsSubId;
    visibleWorld.deliver({ type: "cards_caught_up", subId: cSub, cursor: { epoch: "e1", cardSeq: 0 } });
    save.mockClear();
    saveLazily.mockClear();
    visibleWorld.client.watchThread("t1");
    const vSub = visibleWorld.sent.find((f) => f.type === "subscribe_thread") as { subId: string };
    visibleWorld.deliver({ type: "thread_caught_up", subId: vSub.subId, threadId: "t1", cursor: { epoch: "e1", seq: 1 } });
    expect(save).toHaveBeenCalledTimes(0);
    expect(saveLazily).toHaveBeenCalledTimes(1);
  });

  it("wakes subscribeCards when computerUseState toggles", () => {
    const { client, deliver } = setup({ raf: false });
    const wakes = vi.fn();
    client.subscribeCards(wakes);
    deliver({ type: "computer_use_state", emergencyStopped: true, reason: "test", stoppedAt: 123 } as never);
    expect(wakes).toHaveBeenCalledTimes(1);
  });

  it("keeps published state.cards and cardRevisions immutable when another card_changed arrives before rAF", () => {
    const { client, timers, deliver, flushRaf } = setup({ raf: true });
    const subId = client.getSnapshot().state.cardsSubId;
    deliver({ type: "card_changed", subId, card: { ...card("t1"), status: "idle", cardSeq: 1 } });
    deliver({ type: "card_changed", subId, card: { ...card("t2"), status: "idle", cardSeq: 2 } });
    deliver({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 2 } });
    flushRaf();
    const m0 = client.getSnapshot().state.cards;

    // Publish batch 1 (t1 -> running); rAF has NOT fired yet so snapshot M1 is pending delivery.
    deliver({ type: "card_changed", subId, card: { ...card("t1"), status: "running", cardSeq: 3 } });
    const timer1 = timers.findLast((t) => t.ms === CARD_PUBLISH_MS && !t.cleared);
    expect(timer1).toBeDefined();
    timer1!.cleared = true;
    timer1!.run();

    // Before rAF delivers M1 to React, batch 2 arrives for t2 (idle -> running).
    deliver({ type: "card_changed", subId, card: { ...card("t2"), status: "running", cardSeq: 4 } });

    // rAF delivers M1: M1 MUST NOT contain t2's unpublished running status, and cardRevisions must report only ["t1"].
    flushRaf();
    const m1 = client.getSnapshot().state.cards;
    expect(m1["t1"]?.status).toBe("running");
    expect(m1["t2"]?.status).toBe("idle");
    expect(changedCardKeys(m0, m1)).toEqual(["t1"]);

    // Batch 2 publishes at 150ms: M1 remains immutable and cardRevisions(M1, M2) reports ["t2"].
    const timer2 = timers.findLast((t) => t.ms === CARD_PUBLISH_MS && !t.cleared);
    expect(timer2).toBeDefined();
    timer2!.cleared = true;
    timer2!.run();
    flushRaf();
    const m2 = client.getSnapshot().state.cards;
    expect(m1["t2"]?.status).toBe("idle");
    expect(m2["t2"]?.status).toBe("running");
    expect(changedCardKeys(m1, m2)).toEqual(["t2"]);
  });

  it("avoids scheduling requestAnimationFrame when hidden or when no subscribed listener is affected", () => {
    // Hidden window: text_append and snapshot updates coalesce via microtask without poking rAF / CVDisplayLink.
    const hiddenWorld = setup({ raf: true, hidden: true });
    const hiddenWakes = vi.fn();
    hiddenWorld.client.subscribeThread("t1", hiddenWakes);
    hiddenWorld.client.watchThread("t1");
    for (const [fn] of hiddenWorld.platform.queueMicrotask.mock.calls) fn();
    hiddenWakes.mockClear();
    hiddenWorld.platform.requestAnimationFrame.mockClear();
    hiddenWorld.platform.queueMicrotask.mockClear();
    const hSub = hiddenWorld.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    hiddenWorld.deliver({ type: "text_append", subId: hSub.subId, threadId: "t1", itemId: "m1", offset: 0, text: "hi", streamKind: "assistant_text" });
    expect(hiddenWorld.platform.requestAnimationFrame).not.toHaveBeenCalled();
    expect(hiddenWorld.platform.queueMicrotask).toHaveBeenCalledTimes(1);
    const queued = hiddenWorld.platform.queueMicrotask.mock.calls[0]?.[0];
    queued?.();
    expect(hiddenWakes).toHaveBeenCalledTimes(1);

    // Visible window with only a cards listener: unrelated thread text_append schedules 0 rAF callbacks.
    const visibleWorld = setup({ raf: true, hidden: false });
    visibleWorld.flushRaf();
    const cardWakes = vi.fn();
    visibleWorld.client.subscribeCards(cardWakes);
    visibleWorld.client.watchThread("t1");
    const vSub = visibleWorld.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t1") as { subId: string };
    visibleWorld.flushRaf();
    visibleWorld.platform.requestAnimationFrame.mockClear();
    visibleWorld.deliver({ type: "text_append", subId: vSub.subId, threadId: "t1", itemId: "m1", offset: 0, text: "chunk", streamKind: "assistant_text" });
    expect(visibleWorld.platform.requestAnimationFrame).not.toHaveBeenCalled();
    // Streaming state is still readable lazily via getSnapshot().
    expect(visibleWorld.client.getSnapshot().state.threads["t1"]?.streaming["m1"]).toBe("chunk");
  });
});
