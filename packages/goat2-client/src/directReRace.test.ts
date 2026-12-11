import { describe, expect, it } from "vitest";
import { DIRECT_RE_RACE_BUDGET, DIRECT_RE_RACE_DEBOUNCE_MS, createDirectReRace, type DirectReRaceSignal } from "./directReRace.ts";

/** Manual timers and clock: nothing runs until the test advances time. */
function fakeTime() {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  return {
    timers: {
      setTimeout: (callback: () => void, ms: number) => {
        const id = nextId++;
        timers.set(id, { at: now + ms, callback });
        return id;
      },
      clearTimeout: (id: unknown) => {
        timers.delete(id as number);
      },
    },
    now: () => now,
    pending: () => timers.size,
    async advance(ms: number) {
      const end = now + ms;
      const flush = async () => {
        for (let i = 0; i < 10; i++) await Promise.resolve();
      };
      await flush();
      for (;;) {
        const due = [...timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].callback();
        await flush();
      }
      now = end;
      await flush();
    },
  };
}

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

describe("createDirectReRace", () => {
  it("runs an urgent change at once, folds the debounced run for it, and keeps urgent runs out of the budget", async () => {
    const time = fakeTime();
    const runs: string[] = [];
    const race = createDirectReRace({ ...time, run: async (signature) => void runs.push(signature) });
    race.observe("wifi");
    // A plain observation of the change arms the debounce first; the urgent one for the same change runs at once.
    race.observe("cellular");
    race.observe("cellular", { urgent: true });
    await time.advance(0);
    expect(runs).toEqual(["cellular"]);
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS * 4);
    expect(runs).toEqual(["cellular"]);
    // An urgent observation of an unchanged path (Wi-Fi dropped and came back between two reads) still runs.
    race.observe("cellular", { urgent: true });
    await time.advance(0);
    expect(runs).toEqual(["cellular", "cellular"]);
    // Urgent runs never wait for the budget window.
    for (let index = 0; index < DIRECT_RE_RACE_BUDGET.max + 2; index++) {
      race.observe(index % 2 === 0 ? "wifi" : "cellular", { urgent: true });
      await time.advance(0);
    }
    expect(runs).toHaveLength(2 + DIRECT_RE_RACE_BUDGET.max + 2);
    // An urgent observation while offline is recorded and never runs.
    race.observe("none", { offline: true, urgent: true });
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS * 4);
    expect(runs).toHaveLength(2 + DIRECT_RE_RACE_BUDGET.max + 2);
    race.dispose();
  });

  it("seeds on the first path, then runs once per settled change after the debounce", async () => {
    const time = fakeTime();
    const runs: string[] = [];
    const race = createDirectReRace({ ...time, run: async (reason) => void runs.push(reason) });
    race.observe("wifi");
    await time.advance(10_000);
    expect(runs).toEqual([]);
    race.observe("wifi|vpn");
    race.observe("wifi");
    race.observe("wifi|vpn");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS - 1);
    expect(runs).toEqual([]);
    await time.advance(1);
    expect(runs).toEqual(["wifi|vpn"]);
    race.observe("wifi|vpn");
    await time.advance(10_000);
    expect(runs).toHaveLength(1);
  });

  it("runs one at a time and folds changes during a run into exactly one more", async () => {
    const time = fakeTime();
    const gates: Array<ReturnType<typeof deferred>> = [];
    let started = 0;
    const race = createDirectReRace({
      ...time,
      run: () => {
        started++;
        const gate = deferred();
        gates.push(gate);
        return gate.promise;
      },
    });
    race.observe("a");
    race.observe("b");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(started).toBe(1);
    race.observe("c");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    race.observe("d");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(started).toBe(1);
    gates[0]?.resolve();
    await time.advance(0);
    expect(started).toBe(2);
    // A change during a run still settles for the debounce before the follow-up.
    race.observe("e");
    gates[1]?.resolve();
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS - 1);
    expect(started).toBe(2);
    await time.advance(1);
    expect(started).toBe(3);
    gates[2]?.resolve();
    await time.advance(60_000);
    expect(started).toBe(3);
  });

  it("aborts the run in flight when disposed", async () => {
    const time = fakeTime();
    const signals: DirectReRaceSignal[] = [];
    const gate = deferred();
    const race = createDirectReRace({
      ...time,
      run: (_signature, signal) => {
        signals.push(signal);
        return gate.promise;
      },
    });
    race.observe("a");
    race.observe("b");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(signals[0]?.aborted).toBe(false);
    race.dispose();
    expect(signals[0]?.aborted).toBe(true);
    gate.resolve();
    await time.advance(60_000);
    expect(signals).toHaveLength(1);
  });

  it("keeps to its budget per window and runs the held change when the window frees", async () => {
    const time = fakeTime();
    const at: number[] = [];
    const race = createDirectReRace({ ...time, run: async () => void at.push(time.now()) });
    race.observe("s0");
    for (let i = 1; i <= DIRECT_RE_RACE_BUDGET.max + 2; i++) {
      race.observe(`s${i}`);
      await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    }
    expect(at).toHaveLength(DIRECT_RE_RACE_BUDGET.max);
    await time.advance(DIRECT_RE_RACE_BUDGET.windowMs);
    expect(at).toHaveLength(DIRECT_RE_RACE_BUDGET.max + 1);
    expect((at.at(-1) ?? 0) - (at[0] ?? 0)).toBeGreaterThanOrEqual(DIRECT_RE_RACE_BUDGET.windowMs);
    await time.advance(10 * DIRECT_RE_RACE_BUDGET.windowMs);
    expect(at).toHaveLength(DIRECT_RE_RACE_BUDGET.max + 1);
  });

  it("does not run while offline and runs once when a new path comes back", async () => {
    const time = fakeTime();
    const runs: string[] = [];
    const race = createDirectReRace({ ...time, run: async (reason) => void runs.push(reason) });
    race.observe("wifi");
    race.observe("cellular");
    race.observe("offline", { offline: true });
    await time.advance(10_000);
    expect(runs).toEqual([]);
    race.observe("cellular|vpn");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toEqual(["cellular|vpn"]);
  });

  it("a failed run counts and frees the next one; dispose clears its timers", async () => {
    const time = fakeTime();
    let calls = 0;
    const race = createDirectReRace({
      ...time,
      run: async () => {
        calls++;
        throw new Error("boom");
      },
    });
    race.observe("a");
    race.observe("b");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    race.observe("c");
    await time.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(calls).toBe(2);
    race.observe("d");
    race.dispose();
    expect(time.pending()).toBe(0);
    await time.advance(60_000);
    expect(calls).toBe(2);
  });
});
