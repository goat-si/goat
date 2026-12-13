import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createLowMemoryWatchdog,
  lowMemoryWatchdogEnabled,
  parseLinuxMemAvailableBytes,
} from "./lowMemoryWatchdog.ts";

describe("Desktop H-23 low-memory watchdog", () => {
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
