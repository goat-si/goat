import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { bootRun, evaluatePreflight, mergeRuns, parseHostPids, parseLinuxSwapUsage, parseMacSwapUsage, parseStartLine } from "./run.ts";
import { parseBenchRun } from "./schema.ts";

const SHA = "3333333333333333333333333333333333333333";
const MACHINE = { os: "linux", osRelease: "6.8.0", arch: "x64", cpuModel: "Test CPU", cpuCount: 4, memoryMb: 8192 };
const LIMITS = { minFreeGb: 40, maxSwapMb: 0, maxBackgroundCores: 0.1 };
const CLEAN = { freeGb: 120, swapUsedMb: 0, backgroundCores: 0.02, leftoverHostPids: [] };

describe("preflight", () => {
  test("a clean machine passes every check", () => {
    assert.deepEqual(evaluatePreflight(CLEAN, LIMITS).map((c) => [c.id, c.ok]), [
      ["disk", true], ["swap", true], ["background-cpu", true], ["leftover-hosts", true],
    ]);
  });
  test("each dirty reading fails its own check, and an unreadable one fails too", () => {
    const failing = (readings: Partial<typeof CLEAN> | Record<string, unknown>) =>
      evaluatePreflight({ ...CLEAN, ...readings } as typeof CLEAN, LIMITS).filter((c) => !c.ok).map((c) => c.id);
    assert.deepEqual(failing({ freeGb: 39.9 }), ["disk"]);
    assert.deepEqual(failing({ swapUsedMb: 12 }), ["swap"]);
    assert.deepEqual(failing({ swapUsedMb: null }), ["swap"]);
    assert.deepEqual(failing({ backgroundCores: 0.1 }), ["background-cpu"]);
    assert.deepEqual(failing({ leftoverHostPids: [4242] }), ["leftover-hosts"]);
    assert.deepEqual(failing({ leftoverHostPids: null }), ["leftover-hosts"]);
  });
  test("swap figures from macOS sysctl and Linux meminfo", () => {
    assert.deepEqual(
      parseHostPids("  101 /opt/goat/bin/goat2-host\n  102 goat2-host\n  103 /Applications/GOAT 2.app/Contents/MacOS/GOAT 2\n  104 goat2-host-helper\n"),
      [101, 102],
    );
    assert.equal(parseMacSwapUsage("total = 2048.00M  used = 1024.50M  free = 1023.50M  (encrypted)"), 1024.5);
    assert.equal(parseMacSwapUsage("total = 4.00G  used = 1.50G  free = 2.50G"), 1536);
    assert.equal(parseMacSwapUsage("garbage"), null);
    assert.equal(parseLinuxSwapUsage("MemTotal: 1 kB\nSwapTotal:  2097152 kB\nSwapFree:   1048576 kB\n"), 1024);
    assert.equal(parseLinuxSwapUsage("MemTotal: 1 kB\n"), null);
  });
});

describe("host boot", () => {
  test("only the desktop start line counts", () => {
    assert.deepEqual(parseStartLine('{"wsUrl":"ws://127.0.0.1:4100/ws","port":4100}\n'), { port: 4100 });
    assert.equal(parseStartLine('{"level":"info","msg":"starting"}'), null);
    assert.equal(parseStartLine("goat2-host listening"), null);
  });
  test("boot samples become median metrics, and --merge keeps other metrics of the same commit", () => {
    const run = bootRun(SHA, false, [{ announceMs: 30, readyMs: 40 }, { announceMs: 10, readyMs: 20 }, { announceMs: 20, readyMs: 25 }], MACHINE);
    assert.deepEqual(run.metrics.H1_host_announce_ms, { value: 20, samples: [30, 10, 20] });
    assert.equal(run.metrics.H2_host_ready_ms?.value, 25);
    const existing = parseBenchRun({ ...run, official: true, metrics: { A1_cold_start_s: { value: 2 } } });
    const merged = mergeRuns(existing, run);
    assert.deepEqual(Object.keys(merged.metrics).sort(), ["A1_cold_start_s", "H1_host_announce_ms", "H2_host_ready_ms"]);
    assert.equal(merged.official, false);
    assert.throws(() => mergeRuns({ ...existing, sha: "4".repeat(40) }, run), /measures 4444/);
    assert.throws(() => mergeRuns({ ...existing, machine: { ...MACHINE, cpuCount: 8 } }, run), /another machine/);
  });
});
