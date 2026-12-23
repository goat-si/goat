import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { createMainIdleHeapReclaim } from "./idleHeapReclaim.ts";
import {
  createLowMemoryWatchdog,
  lowMemoryWatchdogEnabled,
  parseLinuxMemAvailableBytes,
  type LowMemoryWatchdogOptions,
} from "./lowMemoryWatchdog.ts";

const MiB = 1024 * 1024;

/** The real watchdog wired to the real main reclaimer as mainSubsystemInstall.ts does, on one hand-driven clock. */
function wired(input: { readonly heap: () => number; readonly gc?: () => void; readonly watchdog?: Partial<LowMemoryWatchdogOptions> }) {
  const state = { now: 1_000_000, gcAt: [] as number[], triggersAt: [] as number[], lines: [] as string[] };
  const reclaimer = createMainIdleHeapReclaim({
    enabled: true,
    log: (line) => state.lines.push(line),
    getHeapUsedBytes: input.heap,
    runGc: () => {
      state.gcAt.push(state.now);
      input.gc?.();
    },
    clock: { now: () => state.now, setTimer: () => 0, clearTimer: () => undefined },
  });
  const watchdog = createLowMemoryWatchdog({
    enabled: true,
    platform: "darwin",
    intervalMs: 0,
    now: () => state.now,
    readRssBytes: () => 527 * MiB,
    readHeapUsedBytes: input.heap,
    readAppWorkingSetBytes: () => 2_100 * MiB,
    reclaimMainHeap: (reason) => reclaimer.reclaimUnderPressure(reason),
    reclaimRenderers: async () => 0,
    publishEvent: () => state.triggersAt.push(state.now),
    log: (line) => state.lines.push(line),
    ...input.watchdog,
  });
  /** The triggers of a desktop session: the 60 s periodic check, and a window blur every 30 s. */
  const run = async (minutes: number) => {
    const start = state.now;
    for (let elapsed = 30_000; elapsed <= minutes * 60_000; elapsed += 30_000) {
      state.now = start + elapsed;
      await watchdog.evaluateNow("window-blur");
      if (elapsed % 60_000 === 0) await watchdog.evaluateNow("periodic");
    }
  };
  return { state, watchdog, reclaimer, run };
}

const gaps = (at: readonly number[]) => at.slice(1).map((value, index) => (value - (at[index] ?? 0)) / 1000);

describe("Desktop H-23 low-memory watchdog", () => {
  it("never forces a GC on a tiny main heap because native RSS is high", async () => {
    const { state, run } = wired({ heap: () => 17 * MiB });
    await run(30);
    assert.deepEqual(state.gcAt, []);
    assert.equal(state.lines.some((line) => line.startsWith("main idle_heap_reclaim")), false);
  });

  it("is wired to the reclaim that keeps the cooldown, never to the forced one", () => {
    const source = readFileSync(new URL("../mainSubsystemInstall.ts", import.meta.url), "utf8");
    assert.match(source, /reclaimMainHeap: \(reason\) => idleHeapReclaim\.reclaimUnderPressure\(reason\)/u);
  });

  it("holds the announced 300 s cooldown across periodic and window-blur triggers", async () => {
    let heap = 140 * MiB;
    const { state, run } = wired({ heap: () => heap, gc: () => { heap -= 1 * MiB; } });
    await run(30);
    assert.ok(state.lines.some((line) => line.includes("next cooldown 300 s")));
    assert.ok(state.gcAt.length >= 2, "a large heap is still collected under pressure");
    for (const gap of gaps(state.gcAt)) assert.ok(gap >= 300, "GC gap " + gap + " s");
  });

  it("backs off to one trigger per 300 s while the pressure stays the same, and starts over after it was gone", async () => {
    let rss = 527 * MiB;
    const { state, run } = wired({ heap: () => 17 * MiB, watchdog: { readRssBytes: () => rss, readAppWorkingSetBytes: () => 700 * MiB } });
    await run(30);
    assert.deepEqual(gaps(state.triggersAt).slice(0, 5), [30, 60, 120, 240, 300]);
    assert.ok(gaps(state.triggersAt).slice(5).every((gap) => gap === 300));

    // Hovering around the threshold does not restart the back-off; five minutes without pressure does.
    const before = state.triggersAt.length;
    for (let i = 0; i < 8; i++) {
      rss = i % 2 === 0 ? 500 * MiB : 527 * MiB;
      await run(0.5);
    }
    assert.ok(state.triggersAt.length - before <= 1);
    rss = 300 * MiB;
    await run(6);
    const recovered = state.triggersAt.length;
    rss = 527 * MiB;
    await run(1);
    assert.equal(state.triggersAt.length - recovered, 2);
  });

  it("reacts again at once when the pressure gets worse: a new critical reason or a quarter more memory", async () => {
    let rss = 800 * MiB;
    let workingSet = 1_000 * MiB;
    const { state, run } = wired({
      heap: () => 17 * MiB,
      watchdog: { readRssBytes: () => rss, readAppWorkingSetBytes: () => workingSet },
    });
    await run(20);
    assert.equal(gaps(state.triggersAt).at(-1), 300);
    let last = state.triggersAt.length;
    await run(0.5);
    assert.equal(state.triggersAt.length, last, "steady pressure waits");
    workingSet = 3_100 * MiB;
    await run(0.5);
    assert.equal(state.triggersAt.length, last + 1, "working_set_critical is new");
    last = state.triggersAt.length;
    rss = 1_100 * MiB;
    await run(0.5);
    assert.equal(state.triggersAt.length, last + 1, "RSS grew by more than a quarter");
  });

  it("keeps the back-off while a second metric hovers around its threshold", async () => {
    let tick = 0;
    const { state, run } = wired({
      heap: () => 17 * MiB,
      watchdog: { readRssBytes: () => 527 * MiB, readAppWorkingSetBytes: () => (tick++ % 2 === 0 ? 1_400 : 2_100) * MiB },
    });
    await run(30);
    assert.ok(state.triggersAt.length <= 11, state.triggersAt.length + " triggers");
    assert.ok(gaps(state.triggersAt).slice(-3).every((gap) => gap >= 300));
  });

  it("reacts at once when the memory left on the machine falls further inside the critical band", async () => {
    let available = 200 * MiB;
    const { state, run } = wired({
      heap: () => 17 * MiB,
      watchdog: { platform: "win32", readOsFreeMem: () => available, readRssBytes: () => 200 * MiB, readAppWorkingSetBytes: () => 700 * MiB },
    });
    await run(20);
    const last = state.triggersAt.length;
    await run(0.5);
    assert.equal(state.triggersAt.length, last, "steady pressure waits");
    available = 20 * MiB;
    await run(0.5);
    assert.equal(state.triggersAt.length, last + 1);
  });

  it("parses Linux /proc/meminfo MemAvailable accurately and honors kill switch", () => {
    const sample = [
      "MemTotal:       16384000 kB",
      "MemFree:          120000 kB",
      "MemAvailable:    4096000 kB",
      "Buffers:          200000 kB",
    ].join("\n");
    assert.equal(parseLinuxMemAvailableBytes(sample), 4_096_000 * 1024);
    assert.equal(parseLinuxMemAvailableBytes("MemFree: 100 kB\n"), null);
    assert.equal(lowMemoryWatchdogEnabled({}), true);
    assert.equal(lowMemoryWatchdogEnabled({ GOAT2_LOW_MEMORY_WATCHDOG: "0" }), false);
  });

  it("never uses os.freemem() on macOS so healthy file-cache pressure does not false-trigger", async () => {
    let reclaimed = 0;
    const published: unknown[] = [];
    const watchdog = createLowMemoryWatchdog({
      enabled: true,
      platform: "darwin",
      intervalMs: 0,
      readOsFreeMem: () => 16 * 1024 * 1024, // Would false-trigger if macOS read os.freemem()!
      readRssBytes: () => 200 * 1024 * 1024,
      readHeapUsedBytes: () => 80 * 1024 * 1024,
      readAppWorkingSetBytes: () => 600 * 1024 * 1024,
      reclaimMainHeap: () => {
        reclaimed += 1;
        return { reclaimed: true, freedBytes: 0 };
      },
      reclaimRenderers: async () => 0,
      publishEvent: (ev) => published.push(ev),
      log: () => undefined,
    });

    const res = await watchdog.evaluateNow("probe");
    assert.equal(res.severity, "normal");
    assert.equal(res.availableMemoryBytes, null);
    assert.equal(reclaimed, 0);
    assert.equal(published.length, 0);
    watchdog.dispose();
  });

  it("triggers warning on low Linux MemAvailable, respects cooldown, and escalates immediately to critical", async () => {
    let nowMs = 100_000;
    let memAvailable = 400 * 1024 * 1024; // < 512 MiB -> warning
    const mainReasons: string[] = [];
    const rendererSeverities: string[] = [];
    const published: Array<{ severity: string; reason: string }> = [];

    const watchdog = createLowMemoryWatchdog({
      enabled: true,
      platform: "linux",
      intervalMs: 0,
      now: () => nowMs,
      readLinuxMemInfo: () => `MemAvailable: ${Math.floor(memAvailable / 1024)} kB\n`,
      readRssBytes: () => 220 * 1024 * 1024,
      readHeapUsedBytes: () => 90 * 1024 * 1024,
      readAppWorkingSetBytes: () => 700 * 1024 * 1024,
      reclaimMainHeap: (reason) => {
        mainReasons.push(reason);
        return { reclaimed: true, freedBytes: 12 * 1024 * 1024 };
      },
      reclaimRenderers: async (severity) => {
        rendererSeverities.push(severity);
        return 1;
      },
      publishEvent: (ev) => published.push({ severity: ev.severity, reason: ev.reason }),
      log: () => undefined,
    });

    const first = await watchdog.evaluateNow("window-blur");
    assert.equal(first.severity, "warning");
    assert.equal(first.reclaimed, true);
    assert.equal(mainReasons.length, 1);
    assert.deepEqual(rendererSeverities, ["warning"]);
    assert.equal(published.length, 1);

    // Second warning within 30s cooldown does not thrash reclaim.
    nowMs += 5_000;
    const cooled = await watchdog.evaluateNow("window-blur");
    assert.equal(cooled.severity, "warning");
    assert.equal(cooled.reclaimed, false);
    assert.equal(mainReasons.length, 1);

    // Escalation to critical (< 256 MiB) bypasses warning cooldown immediately.
    memAvailable = 180 * 1024 * 1024;
    nowMs += 1_000;
    const escalated = await watchdog.evaluateNow("probe");
    assert.equal(escalated.severity, "critical");
    assert.equal(escalated.reclaimed, true);
    assert.equal(mainReasons.length, 2);
    assert.deepEqual(rendererSeverities, ["warning", "critical"]);
    assert.equal(published.length, 2);
    assert.equal(watchdog.status().triggerCount, 2);
    watchdog.dispose();
  });
});
