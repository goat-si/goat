// P5-N (PRD perf.md #14, owner 2026-11-29): after an outage the coordinator's re-check, driven through the real
// HostClient by a model of goat2-host's cards feed (resume from the client's cursor, reset after an index rebuild, bots
// replayed each time), fires no banner by itself, and an ask that opened during the outage still notifies once. The
// 16 ms budget is checked by the perf project (notifications.perf.test.ts, pnpm --filter @goat2/web test:perf).
import { afterEach, describe, expect, it } from "vitest";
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

afterEach(() => {
  delete (globalThis as { requestAnimationFrame?: unknown }).requestAnimationFrame;
});
