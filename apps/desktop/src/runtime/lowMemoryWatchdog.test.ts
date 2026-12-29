import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { createMainIdleHeapReclaim } from "./idleHeapReclaim.ts";
import {
  createLowMemoryWatchdog,
  createWindowPrivateBytesReader,
  lowMemoryWatchdogEnabled,
  parseLinuxMemAvailableBytes,
  type LowMemoryWatchdogOptions,
} from "./lowMemoryWatchdog.ts";

const MiB = 1024 * 1024;

/** One process with this working set, as app.getAppMetrics() reports it (KB). */
const appOf = (workingSetBytes: number) => [{ pid: 1, type: "Browser", memory: { workingSetSize: workingSetBytes / 1024 } }];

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
    readAppMetrics: () => appOf(2_100 * MiB),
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
    const { state, run } = wired({ heap: () => 17 * MiB, watchdog: { readRssBytes: () => rss, readAppMetrics: () => appOf(700 * MiB) } });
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
      watchdog: { readRssBytes: () => rss, readAppMetrics: () => appOf(workingSet) },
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
      watchdog: { readRssBytes: () => 527 * MiB, readAppMetrics: () => appOf((tick++ % 2 === 0 ? 1_400 : 2_100) * MiB) },
    });
    await run(30);
    assert.ok(state.triggersAt.length <= 11, state.triggersAt.length + " triggers");
    assert.ok(gaps(state.triggersAt).slice(-3).every((gap) => gap >= 300));
  });

  it("reacts at once when the memory left on the machine falls further inside the critical band", async () => {
    let available = 200 * MiB;
    const { state, run } = wired({
      heap: () => 17 * MiB,
      watchdog: { platform: "win32", readOsFreeMem: () => available, readRssBytes: () => 200 * MiB, readAppMetrics: () => appOf(700 * MiB) },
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
      readAppMetrics: () => appOf(600 * 1024 * 1024),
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
      readAppMetrics: () => appOf(700 * 1024 * 1024),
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

  /** A watchdog driven by one RSS value, with what it told the windows. */
  function levels(extra: Partial<LowMemoryWatchdogOptions> = {}) {
    let rss = 300 * MiB;
    const told: string[] = [];
    const lines: string[] = [];
    const { state, watchdog } = wired({
      heap: () => 17 * MiB,
      watchdog: {
        readRssBytes: () => rss,
        readAppMetrics: () => appOf(700 * MiB),
        publishEvent: (event, kind) => told.push(kind + ":" + event.severity),
        log: (line) => lines.push(line),
        ...extra,
      },
    });
    const at = async (seconds: number, rssMiB: number) => {
      state.now = 1_000_000 + seconds * 1000;
      rss = rssMiB * MiB;
      await watchdog.evaluateNow("probe");
    };
    return { told, lines, watchdog, at };
  }

  it("tells the windows once that the pressure is over, after it stayed away for 30 s", async () => {
    const { told, lines, watchdog, at } = levels();
    await at(0, 300);
    assert.deepEqual(told, [], "a healthy start says nothing");
    await at(10, 527);
    await at(20, 800);
    assert.deepEqual(told, ["trigger:warning", "trigger:critical"]);
    await at(30, 300);
    await at(59, 300);
    assert.equal(told.length, 2);
    assert.equal(watchdog.status().severity, "critical", "the status is what the windows were told");
    assert.equal(watchdog.status().sampledSeverity, "normal");
    await at(60, 300);
    await at(120, 300);
    assert.deepEqual(told.slice(2), ["level:normal"]);
    assert.equal(watchdog.status().severity, "normal");
    assert.equal(watchdog.status().triggerCount, 2, "a level change reclaims nothing");
    assert.match(lines.join("\n"), /level critical -> normal \(ok, trigger=probe\)/u);
  });

  it("holds the level while a value hovers, and starts the wait again when the clock steps back", async () => {
    const { told, at } = levels();
    await at(0, 527);
    for (let i = 1; i <= 6; i++) await at(i * 20, i % 2 === 1 ? 300 : 527);
    assert.equal(told.some((entry) => entry.startsWith("level")), false);
    await at(130, 300);
    await at(-50, 300);
    await at(-25, 300);
    assert.equal(told.includes("level:normal"), false);
    await at(-20, 300);
    assert.equal(told.at(-1), "level:normal");
  });

  it("raises the level at once while the back-off still holds the reclaim", async () => {
    const { told, watchdog, at } = levels();
    for (const second of [0, 20, 60, 140]) await at(second, 800);
    assert.equal(told.length, 4);
    await at(150, 300);
    await at(180, 300);
    assert.equal(told.at(-1), "level:normal");
    await at(190, 800);
    assert.equal(told.at(-1), "level:critical");
    assert.equal(watchdog.status().triggerCount, 4);
  });

  it("says nothing and reports a normal level behind the kill switch", async () => {
    const { told, watchdog, at } = levels({ enabled: false });
    await at(0, 800);
    assert.deepEqual(told, []);
    assert.equal(watchdog.status().severity, "normal");
    assert.equal(watchdog.status().sampledSeverity, "critical");
  });

  const app = [
    { pid: 10, type: "Browser", memory: { workingSetSize: 527 * 1024 } },
    { pid: 11, type: "GPU", memory: { workingSetSize: 900 * 1024 } },
    { pid: 12, type: "Tab", memory: { workingSetSize: 800 * 1024 } },
    { pid: 13, type: "Utility", name: "Network Service", memory: { workingSetSize: 60 * 1024 } },
  ];

  it("logs private bytes and every process beside rss and the working set, unknown ones marked", async () => {
    const { lines, watchdog, at } = levels({
      readAppMetrics: () => app,
      readPrivateBytes: async (report) => {
        report(10, 210 * MiB);
        report(12, 340 * MiB);
        throw new Error("one reader failed");
      },
    });
    await at(0, 527);
    assert.match(
      lines.at(-1) ?? "",
      /rss=527 MiB, .*workingSet=2287 MiB, privateBytes=550 MiB \(2 of 4 processes\), per process workingSet\/private MiB: Browser#10 527\/210, GPU#11 900\/\?, Tab#12 800\/340, Network Service#13 60\/\?$/u,
    );
    const reading = watchdog.status().lastAppMemory;
    assert.equal(reading?.privateBytes, 550 * MiB);
    assert.equal(reading?.processes.length, 4);
  });

  it("takes Electron's own private bytes where it reports them, without asking the windows", async () => {
    let asked = 0;
    const { lines, at } = levels({
      readAppMetrics: () => [
        { pid: 10, type: "Browser", memory: { workingSetSize: 527 * 1024, privateBytes: 300 * 1024 } },
        { pid: 11, type: "GPU", memory: { workingSetSize: 90 * 1024, privateBytes: 40 * 1024 } },
      ],
      readPrivateBytes: async () => void (asked += 1),
    });
    await at(0, 527);
    assert.match(lines.at(-1) ?? "", /privateBytes=340 MiB, per process workingSet\/private MiB: Browser#10 527\/300, GPU#11 90\/40$/u);
    assert.equal(asked, 0);
  });

  it("never lets a private reading that does not come hold back the event or the next reclaim", async () => {
    let rss = 527 * MiB;
    const { state, watchdog } = wired({
      heap: () => 17 * MiB,
      watchdog: {
        readRssBytes: () => rss,
        readAppMetrics: () => app,
        readPrivateBytes: (report) => {
          report(10, 210 * MiB);
          return new Promise(() => undefined);
        },
      },
    });
    const first = watchdog.evaluateNow("probe");
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(state.triggersAt.length, 1, "the event is out while the log still waits");
    rss = 800 * MiB;
    const second = watchdog.evaluateNow("probe");
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(state.triggersAt.length, 2, "worse pressure is acted on meanwhile");
    await Promise.all([first, second]);
    assert.equal(state.lines.filter((line) => line.includes("privateBytes=210 MiB (1 of 4 processes)")).length, 2);
  });

  it("asks each window for its private bytes and takes the answer only from that window's trusted page", async () => {
    const sent: Array<{ id: number; op: string }> = [];
    const [a, b, gone] = [{ name: "a" }, { name: "b" }, { name: "gone" }];
    const reader = createWindowPrivateBytesReader<{ sender: unknown; trusted?: boolean }>({
      windows: () => [
        { sender: a, pid: 21, send: (request) => void sent.push(request) },
        { sender: b, pid: 22, send: (request) => void sent.push(request) },
        { sender: gone, pid: 23, send: () => { throw new Error("destroyed"); } },
      ],
      trusted: (event) => event.trusted !== false,
    });
    const seen: Array<[number, number]> = [];
    let done = false;
    const reading = reader.read((pid, bytes) => void seen.push([pid, bytes])).then(() => (done = true));
    assert.deepEqual(sent.map((request) => request.op), ["private-bytes", "private-bytes"]);
    assert.ok(sent.every((request) => request.id < 0), "never an id of the reclaim probes, which count up from 1");
    const [first, second] = sent;
    reader.answer({ sender: b }, { id: first?.id, privateBytes: 1 });
    reader.answer({ sender: a, trusted: false }, { id: first?.id, privateBytes: 1 });
    reader.answer({ sender: a }, { id: 1, privateBytes: 1 });
    reader.answer({ sender: a }, null);
    assert.deepEqual(seen, []);
    reader.answer({ sender: a }, { id: first?.id, privateBytes: 5 * MiB });
    await Promise.resolve();
    assert.equal(done, false);
    reader.answer({ sender: b }, { id: second?.id, privateBytes: -4 });
    await reading;
    assert.deepEqual(seen, [[21, 5 * MiB]], "a value that is no size stays unknown");
  });

  it("keeps overlapping private reads apart, and lets go of a window that never answers", async () => {
    const sent: number[] = [];
    const page = { name: "page" };
    const reader = createWindowPrivateBytesReader<{ sender: unknown }>({
      windows: () => [{ sender: page, pid: 21, send: ({ id }) => void sent.push(id) }],
      trusted: () => true,
    });
    const seen: string[] = [];
    const first = reader.read((_pid, bytes) => void seen.push("first " + bytes));
    const second = reader.read((_pid, bytes) => void seen.push("second " + bytes));
    reader.answer({ sender: page }, { id: sent[0], privateBytes: 1 });
    await first;
    await second;
    reader.answer({ sender: page }, { id: sent[1], privateBytes: 2 });
    assert.deepEqual(seen, ["first 1"], "the unanswered request ended with its time limit");
  });

  it("is wired to Electron's metrics, main's own private bytes and the windows' preloads", () => {
    const source = readFileSync(new URL("../mainSubsystemInstall.ts", import.meta.url), "utf8");
    assert.match(source, /readAppMetrics: \(\) => app\.getAppMetrics\(\)/u);
    assert.match(source, /readPrivateBytes: \(report\) => Promise\.allSettled\(/u, "one failed reading keeps the others");
    assert.match(source, /process\.getProcessMemoryInfo\(\)\.then\(\(memory\) => report\(process\.pid, memory\.private \* 1024\)\)/u);
    assert.match(source, /windowPrivateBytes\.read\(report\)/u);
    assert.match(source, /ipcMain\.on\(IPC_CHANNELS\.RENDERER_MEMORY_SAMPLE, onRendererMemorySample\)/u);
    assert.match(source, /ipcMain\.removeListener\(IPC_CHANNELS\.RENDERER_MEMORY_SAMPLE, onRendererMemorySample\)/u);
    assert.match(source, /BLUR_WATCHDOG_MIN_INTERVAL_MS = 10_000/u);
    assert.match(source, /powerMonitor\.on\("suspend", onPowerSuspend\)/u);
    assert.match(source, /powerMonitor\.on\("resume", onPowerResume\)/u);
    assert.match(source, /powerMonitor\.on\("on-battery", onBatteryPower\)/u);
    assert.match(source, /powerMonitor\.on\("on-ac", onAcPower\)/u);
    assert.match(source, /powerMonitor\.removeListener\("suspend", onPowerSuspend\)/u);
    assert.match(source, /powerMonitor\.removeListener\("resume", onPowerResume\)/u);
    assert.match(source, /powerMonitor\.removeListener\("on-battery", onBatteryPower\)/u);
    assert.match(source, /powerMonitor\.removeListener\("on-ac", onAcPower\)/u);
  });

  it("pauses periodic polling during suspend and slows polling on battery power", (t) => {
    t.mock.timers.enable({ apis: ["setInterval"] });
    let samples = 0;
    const watchdog = createLowMemoryWatchdog({
      enabled: true,
      platform: "darwin",
      intervalMs: 60_000,
      batteryIntervalMs: 180_000,
      initiallyOnBattery: true,
      readRssBytes: () => {
        samples += 1;
        return 120 * MiB;
      },
      readHeapUsedBytes: () => 20 * MiB,
      readAppMetrics: () => appOf(300 * MiB),
      reclaimMainHeap: () => ({ reclaimed: false, freedBytes: 0 }),
      reclaimRenderers: async () => 0,
      publishEvent: () => undefined,
      log: () => undefined,
    });

    // On battery: 60s and 120s should not fire; 180s fires once.
    t.mock.timers.tick(120_000);
    assert.equal(samples, 0);
    t.mock.timers.tick(60_000);
    assert.equal(samples, 1);

    // Pausing stops periodic polling completely.
    watchdog.setPaused(true);
    t.mock.timers.tick(600_000);
    assert.equal(samples, 1);

    // Switching to AC while paused stays paused until resumed.
    watchdog.setPowerMode("ac");
    t.mock.timers.tick(120_000);
    assert.equal(samples, 1);

    // Resuming on AC polls at the 60s cadence.
    watchdog.setPaused(false);
    t.mock.timers.tick(60_000);
    assert.equal(samples, 2);
    t.mock.timers.tick(60_000);
    assert.equal(samples, 3);

    watchdog.dispose();
    t.mock.timers.tick(300_000);
    assert.equal(samples, 3);
  });
});
