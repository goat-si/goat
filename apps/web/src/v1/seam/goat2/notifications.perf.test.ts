// P5-N perf gate (PRD perf.md #14, owner 2026-11-29): with 10,000 cards, every reconnect's notification re-check (the
// cards_caught_up frame through the real HostClient and the coordinator, fed by a model of goat2-host's cards feed with
// bots replayed) stays within 16 ms. Sampling rule: 1 warm-up round of each kind, then 10 resumes (from the client's
// cursor), 3 resets after an index rebuild that renumbers every cardSeq, 3 resets after a thread was deleted
// (thread_missing), 1 reset after 2,000 threads were deleted in one outage, and 1 resume carrying a real new ask with
// all 10,000 cards (it notifies once). Every sample is wall-clock time and must
// be at most 16 ms (review P1 on 673bb0e: no retakes); all samples are printed. A run that lands on a long scheduler
// pause on a busy shared machine fails and is looked into, never retried away. Runs in its own vitest project
// (pnpm --filter @goat2/web test:perf, node --expose-gc: setup garbage is collected before each timed step), never in
// the full unit suite. Setup is slow (about 10 s per 10,000-card reset): the client store copies its card map on every
// card_changed frame, which the timed step does not include.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../../../host/wire.ts";
import { at, connectedDesk } from "./notificationsHostHarness.ts";

const BUDGET_MS = 16;

describe("notification re-check after a reconnect, 10,000 cards (PRD perf.md #14)", () => {
  it("each sampled resume and reset stays under 16 ms with no banner; a real new ask notifies once", () => {
    const d = connectedDesk(10_000);
    d.connect();
    d.drop(); d.connect(); d.drop(); d.index.rebuild(); d.connect();
    const log: string[] = [];
    let deleted = 0;
    /** One reconnect of a kind, timed. */
    const sample = (kind: "resume" | "reset" | "deletion" | "bulk") => {
      d.drop();
      if (kind === "reset") d.index.rebuild();
      if (kind === "deletion") d.index.remove("t" + (100 + deleted++));
      if (kind === "bulk") for (let i = 0; i < 2_000; i++) d.index.remove("t" + (2_000 + i));
      const r = d.connect();
      expect(r.reset).toBe(kind === "resume" ? null : kind === "reset" ? "epoch_changed" : "thread_missing");
      if (kind === "resume") expect(r.sent).toBe(0);
      if (kind === "bulk") expect(r.sent).toBe(10_000 - deleted - 2_000);
      log.push(kind + " " + r.ms.toFixed(2) + "ms");
      return r.ms;
    };
    const kept: Array<[string, number]> = [];
    for (let i = 0; i < 10; i++) kept.push(["resume", sample("resume")]);
    for (let i = 0; i < 3; i++) kept.push(["reset", sample("reset")]);
    expect(d.shown).toEqual([]);
    // A real ask opened during the outage, with all 10,000 cards (review P2 on e19738c): notifies once, timed and logged.
    d.drop();
    d.change("t31", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which branch?" } as ThreadCard["needsYou"], needsYouAt: at(29) });
    const withAsk = d.connect();
    expect([withAsk.reset, withAsk.sent]).toEqual([null, 1]);
    expect(d.client.getSnapshot().state.cards ? Object.keys(d.client.getSnapshot().state.cards).length : 0).toBe(10_000);
    log.push("new ask " + withAsk.ms.toFixed(2) + "ms");
    kept.push(["new ask", withAsk.ms]);
    expect(d.shown.map((n) => n.title)).toEqual(["Input needed"]);
    for (let i = 0; i < 3; i++) kept.push(["deletion", sample("deletion")]);
    kept.push(["bulk", sample("bulk")]);
    console.info("P5-N reconnect re-check, 10,000 cards: " + log.join("; "));
    expect(d.shown).toHaveLength(1);
    for (const [kind, ms] of kept) expect([kind, ms <= BUDGET_MS]).toEqual([kind, true]);
  }, 600_000);
});

// Owner 2026-11-30 (PRD perf.md: a hidden window streaming stays within 5% CPU): while the window is hidden, a thread
// streaming next to 10,000 cards (the host changes its card on every line, 50 a second here) wakes the notification
// coordinator and the dock badge at most once per 250 ms each, and each wake looks only at the changed card: no pass
// over all cards. Measured over 20 s of simulated streaming (fake clock and timers, real work timed with
// performance.now): the time spent in the two watchers must be at most 0.5% of the streamed time (a tenth of the 5%
// budget, which also covers the renderer's other work, the main process and the host). The run's finish notifies once.
describe("notifications while a hidden window streams, 10,000 cards (owner 2026-11-30)", () => {
  afterEach(() => vi.useRealTimers());

  it("coalesced, changed-card-only wakes stay within a tenth of the hidden-window CPU budget; the finish notifies once", async () => {
    (globalThis as { requestAnimationFrame?: (cb: () => void) => number }).requestAnimationFrame = () => 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    const badge: number[] = [];
    const d = connectedDesk(10_000, { wake: "watch", badge: (n) => badge.push(n), countPasses: true });
    d.connect();
    await vi.advanceTimersByTimeAsync(1_000);
    const start = { ...d.watch };
    const SECONDS = 20;
    let fold = 0;
    for (let i = 0; i < SECONDS * 50; i++) {
      const t0 = performance.now();
      d.live("t40", { status: "running" });
      fold += performance.now() - t0;
      await vi.advanceTimersByTimeAsync(20);
    }
    d.live("t40", { status: "idle", latestRunCompletedAt: at(52), latestRunOutcome: "completed" });
    await vi.advanceTimersByTimeAsync(250);
    const wakes = d.watch.wakes - start.wakes;
    const ms = d.watch.ms - start.ms;
    console.info(
      "P5-N hidden streaming, 10,000 cards, " + SECONDS + " s at 50 card changes/s: " + wakes + " watcher wakes, " + ms.toFixed(2) +
        " ms in the watchers (" + ((ms / (SECONDS * 1000)) * 100).toFixed(3) + "% of the time), full passes " +
        (d.watch.fullPasses - start.fullPasses) + "; client store fold " + fold.toFixed(0) + " ms (outside the notification path)",
    );
    expect(d.watch.fullPasses).toBe(start.fullPasses);
    // Two watchers, each at most 4 wakes a second, plus the finish.
    expect(wakes).toBeLessThanOrEqual(2 * (SECONDS * 4 + 2));
    expect(ms).toBeLessThanOrEqual(SECONDS * 1000 * 0.005);
    expect(d.shown.map((n) => [n.title, n.body])).toEqual([["Thread completed", "Thread 40"]]);
    expect(badge.at(-1)).toBe(badge[0]);
    delete (globalThis as { requestAnimationFrame?: unknown }).requestAnimationFrame;
  }, 600_000);
});
