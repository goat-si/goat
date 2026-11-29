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
import { describe, expect, it } from "vitest";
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
