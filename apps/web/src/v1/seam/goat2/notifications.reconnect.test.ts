// P5-N (PRD perf.md #14, owner 2026-11-29): after an outage the coordinator's re-check, driven through the real
// HostClient by a model of goat2-host's cards feed (resume from the client's cursor, reset after an index rebuild, bots
// replayed each time), fires no banner by itself, and an ask that opened during the outage still notifies once. The
// 16 ms budget is checked by the perf project (notifications.perf.test.ts, pnpm --filter @goat2/web test:perf).
import { afterEach, describe, expect, it, vi } from "vitest";
import { needsYouCount } from "../../../requests/needsYouCount.ts";
import type { ThreadCard } from "../../../host/wire.ts";
import { at, connectedDesk } from "./notificationsHostHarness.ts";

describe("notifications across reconnects on the real client (P5-N)", () => {
  it("resume and reset with every bot replayed fire no banner; a new ask from the outage notifies once", () => {
    const d = connectedDesk(1_000);
    const first = d.connect();
    expect(first.after).toBeUndefined();
    expect(first.sent).toBe(1_000);
    for (let round = 0; round < 3; round++) {
      d.drop();
      const cursor = d.cursor();
      const resume = d.connect();
      // The client resumes from the cursor the host gave it; the host answers nothing new.
      expect(resume.after).toEqual(cursor);
      expect([resume.reset, resume.sent]).toEqual([null, 0]);
      d.drop();
      d.index.rebuild();
      const reset = d.connect();
      expect([reset.reset, reset.sent]).toEqual(["epoch_changed", 1_000]);
    }
    expect(d.shown).toEqual([]);
    d.drop();
    d.change("t31", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which branch?" } as ThreadCard["needsYou"], needsYouAt: at(29) });
    const resumed = d.connect();
    expect([resumed.reset, resumed.sent]).toEqual([null, 1]);
    expect(d.shown.map((n) => n.title)).toEqual(["Input needed"]);
    d.drop();
    d.index.rebuild();
    d.connect();
    expect(d.shown).toHaveLength(1);
  });

  it("an ask opened in the same outage as an index rebuild notifies, even with an unchanged log stamp (review P1 on 5336407)", () => {
    const d = connectedDesk(300);
    d.connect();
    d.drop();
    d.change("t31", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which branch?" } as ThreadCard["needsYou"], needsYouAt: at(29) }, { sameStamp: true });
    d.index.rebuild();
    const reset = d.connect();
    expect(reset.reset).toBe("epoch_changed");
    expect(d.shown.map((n) => n.title)).toEqual(["Input needed"]);
  });

  it("a thread deleted during an outage resets with thread_missing; the client drops it, nothing notifies (review P2 on 5336407)", () => {
    const d = connectedDesk(300);
    d.connect();
    d.drop();
    d.index.remove("t40");
    const reset = d.connect();
    expect([reset.reset, reset.sent]).toEqual(["thread_missing", 299]);
    expect(d.client.getSnapshot().state.cards.t40).toBeUndefined();
    expect(d.shown).toEqual([]);
    // A cursor past the end (a host that lost cards) resets as invalid_cursor.
    d.drop();
    for (const id of [...d.index.cards.keys()].slice(0, 5)) d.index.remove(id);
    d.index.rebuild();
    d.index.epoch = d.cursor()!.epoch;
    const past = d.connect();
    expect(past.reset).toBe("invalid_cursor");
    expect(d.shown).toEqual([]);
  });

  it("results from an outage the client batched away (one animation frame) still collapse into one summary (review P1 on bfc8673)", () => {
    const frames: Array<() => void> = [];
    (globalThis as { requestAnimationFrame?: (cb: () => void) => number }).requestAnimationFrame = (cb) => frames.push(cb);
    const flush = () => { for (const cb of frames.splice(0)) cb(); };
    const d = connectedDesk(300);
    d.connect();
    flush();
    d.drop();
    d.change("t31", { status: "idle", latestRunCompletedAt: at(40), latestRunOutcome: "completed" });
    d.change("t32", { status: "idle", latestRunCompletedAt: at(41), latestRunOutcome: "completed" });
    d.connect();
    // One frame for the whole outage: the coordinator sees caught-up before and caught-up after, nothing between.
    flush();
    expect(d.shown.map((n) => n.title)).toEqual(["2 threads finished"]);
  });

  it("a lag reset on the same subscription, batched into one animation frame, still collapses results (review P1 on 9203d13)", () => {
    const frames: Array<() => void> = [];
    (globalThis as { requestAnimationFrame?: (cb: () => void) => number }).requestAnimationFrame = (cb) => frames.push(cb);
    const flush = () => { for (const cb of frames.splice(0)) cb(); };
    const d = connectedDesk(300);
    d.connect();
    flush();
    const subId = d.client.getSnapshot().state.cardsSubId;
    d.change("t31", { status: "idle", latestRunCompletedAt: at(40), latestRunOutcome: "completed" });
    d.change("t32", { status: "idle", latestRunCompletedAt: at(41), latestRunOutcome: "completed" });
    d.lagReset();
    flush();
    expect(d.client.getSnapshot().state.cardsSubId).toBe(subId);
    expect(d.shown.map((n) => n.title)).toEqual(["2 threads finished"]);
  });
});

describe("notifications while the window is hidden (S19 FAIL @ 55e2476)", () => {
  // A hidden or covered window gets no animation frames (Chromium): the stub queues them and never runs them. Timers
  // and the clock are faked so the watcher's 250 ms coalescing is stepped by hand.
  const hidden = () => {
    (globalThis as { requestAnimationFrame?: (cb: () => void) => number }).requestAnimationFrame = () => 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  };
  const finish = (d: ReturnType<typeof connectedDesk>, id: string, minute: number) => {
    d.live(id, { status: "running" });
    d.live(id, { status: "idle", latestRunCompletedAt: at(minute), latestRunOutcome: "completed" });
  };

  it("a thread finishing while the window is hidden or covered notifies from the card watcher; the animation-frame wake would not", async () => {
    hidden();
    const badge: number[] = [];
    const w = connectedDesk(300, { wake: "watch", badge: (n) => badge.push(n) });
    w.connect();
    await vi.advanceTimersByTimeAsync(1_000);
    // After a quiet spell the first change wakes the watcher at once (a microtask), no timer needed.
    finish(w, "t31", 50);
    await Promise.resolve();
    await Promise.resolve();
    expect(w.shown.map((n) => [n.title, n.body])).toEqual([["Thread completed", "Thread 31"]]);
    // The dock badge follows while hidden: t31 is not waiting; a new ask on t32 adds one.
    const before = badge.at(-1)!;
    expect(before).toBe(needsYouCount(Object.values(w.client.getSnapshot().state.cards)));
    w.live("t32", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which branch?" } as ThreadCard["needsYou"], needsYouAt: at(51) });
    await vi.advanceTimersByTimeAsync(250);
    expect(badge.at(-1)).toBe(before + 1);
    expect(w.shown.map((n) => n.title)).toEqual(["Thread completed", "Input needed"]);
    // The animation-frame wake (how 55e2476 was wired) hears nothing while hidden: this is what S19 saw.
    const frame = connectedDesk(300, { wake: "frame" });
    frame.connect();
    finish(frame, "t31", 50);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(frame.shown).toEqual([]);
  });

  it("coalesces wakes (at most one per 250 ms) and looks only at the changed cards; anything a route reads forces a full look", async () => {
    hidden();
    const w = connectedDesk(300, { wake: "watch", countPasses: true });
    w.connect();
    await vi.advanceTimersByTimeAsync(0);
    const passes = w.watch.fullPasses;
    const wakes = w.watch.wakes;
    // A streaming thread: 100 card changes in one second, then its run finishes, all while hidden.
    for (let i = 0; i < 100; i++) {
      w.live("t40", { status: "running" });
      await vi.advanceTimersByTimeAsync(10);
    }
    w.live("t40", { status: "idle", latestRunCompletedAt: at(52), latestRunOutcome: "completed" });
    await vi.advanceTimersByTimeAsync(250);
    expect(w.watch.wakes - wakes).toBeLessThanOrEqual(6);
    expect(w.watch.fullPasses).toBe(passes);
    expect(w.shown.map((n) => [n.title, n.body])).toEqual([["Thread completed", "Thread 40"]]);
    // A worker under a bot asking, looked at alone: the bot banner names its bot.
    w.live("t33", { status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Push?" } as ThreadCard["needsYou"], needsYouAt: at(53) });
    await vi.advanceTimersByTimeAsync(250);
    expect(w.watch.fullPasses).toBe(passes);
    expect(w.shown.at(-1)?.title).toContain("Bot 3");
    // A new thread arriving is a card another route may read: one full look.
    w.live("t40", { kind: "bot", botId: "b99" } as Partial<ThreadCard>);
    await vi.advanceTimersByTimeAsync(250);
    expect(w.watch.fullPasses).toBe(passes + 1);
  });
});

afterEach(() => {
  vi.useRealTimers();
  delete (globalThis as { requestAnimationFrame?: unknown }).requestAnimationFrame;
});
