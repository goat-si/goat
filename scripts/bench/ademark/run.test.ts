import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { platform, tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { parseProcessTable, parseWindowsProcessTable, readTreeFootprint, treeFootprint } from "./footprint.ts";
import {
  type BootSample,
  bootOnce,
  bootRun,
  DRY_RUN_SHA,
  evaluatePreflight,
  FAKE_HOST,
  mergeRuns,
  parseHostPids,
  parseLinuxSwapUsage,
  parseMacSwapUsage,
  parseStartLine,
} from "./run.ts";
import { parseBenchRun } from "./schema.ts";

const SHA = "3333333333333333333333333333333333333333";
const RUN_TS = fileURLToPath(new URL("./run.ts", import.meta.url));
const SCRATCH = mkdtempSync(join(tmpdir(), "goat2-ademark-test-"));
after(() => rmSync(SCRATCH, { recursive: true, force: true }));

const sample = (announceMs: number, readyMs: number, rssMb: number | null = null, children: number | null = null): BootSample => ({
  announceMs, readyMs, rssMb, children, hostPid: null, descendantPids: [],
});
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
    const run = bootRun(SHA, false, [sample(30, 40), sample(10, 20), sample(20, 25)], MACHINE);
    assert.deepEqual(run.metrics.H1_host_announce_ms, { value: 20, samples: [30, 10, 20] });
    assert.equal(run.metrics.H2_host_ready_ms?.value, 25);
    const existing = parseBenchRun({ ...run, official: true, metrics: { A1_cold_start_s: { value: 2 } } });
    const merged = mergeRuns(existing, run);
    assert.deepEqual(Object.keys(merged.metrics).sort(), ["A1_cold_start_s", "H1_host_announce_ms", "H2_host_ready_ms"]);
    assert.equal(merged.official, false);
    assert.throws(() => mergeRuns({ ...existing, sha: "4".repeat(40) }, run), /measures 4444/);
    assert.throws(() => mergeRuns({ ...existing, machine: { ...MACHINE, cpuCount: 8 } }, run), /another machine/);
  });
  test("--merge replaces the host-boot metrics as one set, so a stale footprint cannot survive", () => {
    const old = parseBenchRun({
      ...bootRun(SHA, true, [sample(5, 6, 300, 4)], MACHINE),
      metrics: { A1_cold_start_s: { value: 2 }, H1_host_announce_ms: { value: 5 }, H3_host_rss_mb: { value: 300 }, H4_host_children: { value: 4 } },
    });
    const next = bootRun(SHA, true, [sample(7, 8, 120, 1), sample(7, 8)], MACHINE);
    const merged = mergeRuns(old, next);
    assert.deepEqual(Object.keys(merged.metrics).sort(), ["A1_cold_start_s", "H1_host_announce_ms", "H2_host_ready_ms"]);
    assert.equal(merged.metrics.H1_host_announce_ms?.value, 7);
  });
  test("footprint metrics are recorded only when every sample has one", () => {
    const full = bootRun(SHA, false, [sample(1, 2, 80, 1), sample(1, 2, 120, 3), sample(1, 2, 100, 2)], MACHINE);
    assert.deepEqual(full.metrics.H3_host_rss_mb, { value: 100, samples: [80, 120, 100] });
    assert.deepEqual(full.metrics.H4_host_children, { value: 2, samples: [1, 3, 2] });
    const partial = bootRun(SHA, false, [sample(1, 2, 80, 1), sample(1, 2)], MACHINE);
    assert.deepEqual(Object.keys(partial.metrics).sort(), ["H1_host_announce_ms", "H2_host_ready_ms"]);
  });
});

describe("process tree footprint", () => {
  const table = parseProcessTable(
    "  1     0  1000 Ss\n 10     1  2048 S\n 11    10  1024 S+\n 12    11   512 R\n 13    10   512 S\n 20     1  9999 S\nPID PPID RSS STAT\n",
  );
  test("sums the root and every descendant, and lists the descendants", () => {
    assert.deepEqual(treeFootprint(table, 10), { rssMb: 4, descendantPids: [11, 12, 13] });
    assert.deepEqual(treeFootprint(table, 12), { rssMb: 0.5, descendantPids: [] });
  });
  test("a root that is not in the table has no footprint, and a pid cycle cannot loop", () => {
    assert.equal(treeFootprint(table, 99), null);
    assert.deepEqual(treeFootprint(parseProcessTable("5 6 1024 S\n6 5 1024 S\n"), 5), { rssMb: 2, descendantPids: [6] });
  });
  test("an exited root has no footprint, and exited descendants are not counted but their children are", () => {
    assert.equal(treeFootprint(parseProcessTable("5 1 0 Z\n6 5 1024 S\n"), 5), null);
    assert.deepEqual(treeFootprint(parseProcessTable("5 1 1024 S\n6 5 0 Z+\n7 6 1024 S\n"), 5), { rssMb: 2, descendantPids: [7] });
  });
  test("Windows rows: working set bytes, console hosts left out, and a reused parent pid is not a parent", () => {
    // pid ppid workingSetBytes createdMs consoleHost; CRLF as Windows PowerShell writes it, plus noise lines.
    const rows = parseWindowsProcessTable(
      "10 1 2097152 1000 0\r\n11 10 1048576 1001 1\r\n12 10 1048576 1002 0\r\n13 12 524288 1003 0\r\n" +
        "14 10 9999999 900 0\r\n15 14 1048576 1004 0\r\n16 10 1048576 0 0\r\n\r\n",
    );
    assert.ok(rows !== null);
    assert.equal(rows.length, 7);
    assert.deepEqual(rows[0], { pid: 10, ppid: 1, rssKb: 2048, zombie: false, startedMs: 1000, consoleHost: false });
    // 11 is the console host (not counted); 14 names 10 as parent but started before it (an older process whose
    // parent's pid was reused), so neither 14 nor its child 15 belongs to the tree; 16 has no creation time and is kept.
    assert.deepEqual(treeFootprint(rows, 10), { rssMb: 4.5, descendantPids: [12, 13, 16] });
    assert.deepEqual(treeFootprint(rows, 14), { rssMb: 10.5, descendantPids: [15] });
  });
  test("Windows: a malformed or empty table is refused, so a missing row cannot understate the footprint", () => {
    assert.equal(parseWindowsProcessTable("10 1 2097152 1000 0\r\n11 10  1001 0\r\n"), null);
    assert.equal(parseWindowsProcessTable("10 1 2097152 1000 0\r\n17 10 1 2 3\r\n"), null);
    assert.equal(parseWindowsProcessTable("\r\n"), null);
  });
  test("the live process table answers for this test process on every platform", () => {
    const own = readTreeFootprint(process.pid);
    assert.ok(own !== null, "the process table of this machine is readable");
    assert.ok(own.rssMb > 0, "this process has resident memory");
    assert.equal(readTreeFootprint(2 ** 31 - 2), null, "a pid that does not run has no footprint");
  });
});

describe("host boot against fake-host.ts (no goat2-host build needed)", () => {
  test("one boot is timed and measured, and neither the host nor its helper outlives it", async () => {
    const s = await bootOnce(FAKE_HOST, 30_000, null);
    assert.ok(s.announceMs > 0, "start line time");
    assert.ok(s.readyMs >= s.announceMs, "/health comes after the start line");
    assert.equal(s.children, 1, "fake-host runs exactly one helper");
    assert.ok((s.rssMb ?? 0) > 0, "the tree has resident memory");
    for (const pid of [s.hostPid, ...s.descendantPids]) {
      assert.throws(() => process.kill(pid as number, 0), { code: "ESRCH" }, `pid ${pid} is still running`);
    }
  });
  test("--dry-run writes a schema-valid run that diffs clean against itself", () => {
    const out = join(SCRATCH, "dry.json");
    const boot = spawnSync(process.execPath, [RUN_TS, "--mode", "host-boot", "--dry-run", "--runs", "2", "--out", out], { encoding: "utf8" });
    assert.equal(boot.status, 0, boot.stderr);
    assert.match(boot.stderr, /not a baseline/);
    const run = parseBenchRun(JSON.parse(readFileSync(out, "utf8")));
    assert.equal(run.sha, DRY_RUN_SHA);
    assert.equal(run.official, false);
    assert.equal(run.metrics.H1_host_announce_ms?.samples?.length, 2);
    assert.deepEqual(Object.keys(run.metrics).sort(), ["H1_host_announce_ms", "H2_host_ready_ms", "H3_host_rss_mb", "H4_host_children"]);
    const diff = (...extra: string[]) =>
      spawnSync(process.execPath, [RUN_TS, "--mode", "diff", "--before", out, "--after", out, ...extra], { encoding: "utf8" });
    const refused = diff();
    assert.equal(refused.status, 2, "a dry run is not a baseline without --allow-dry-run");
    assert.match(refused.stderr, /--allow-dry-run/);
    const check = diff("--allow-dry-run");
    assert.equal(check.status, 0, check.stderr);
    assert.match(check.stdout, /H2_host_ready_ms/);
    assert.match(check.stdout, /checks the harness/);
  });
  test("--dry-run refuses anything that would pass its numbers off as a baseline", () => {
    for (const extra of [["--official"], ["--merge"], ["--drop-caches"], ["--sha", SHA], ["--host-binary", "/bin/true"]]) {
      const r = spawnSync(process.execPath, [RUN_TS, "--mode", "host-boot", "--dry-run", ...extra], { encoding: "utf8" });
      assert.equal(r.status, 2, extra.join(" "));
      assert.match(r.stderr, /--dry-run/);
    }
  });
});
