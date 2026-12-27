import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";

import { applyDesktopDiskCacheCap, DESKTOP_DISK_CACHE_SIZE_BYTES, startLocalCrashDumps } from "./localCrashDumps.ts";
import { pruneLocalCrashDumps } from "./localCrashDumpsPrune.ts";

const scratchDirs: string[] = [];
afterEach(() => {
  for (const dir of scratchDirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});
function scratch(): string {
  const dir = mkdtempSync(join(tmpdir(), "goat2-crash-dumps-"));
  scratchDirs.push(dir);
  return dir;
}

function writeDump(path: string, bytes: number, mtimeMs: number): void {
  writeFileSync(path, Buffer.alloc(bytes, 0x41));
  const at = new Date(mtimeMs);
  utimesSync(path, at, at);
}

describe("local crash reports (#5631)", () => {
  it("keeps dumps in <data dir>/crashes, sets the folder before starting and never uploads", () => {
    const calls: unknown[][] = [];
    const result = startLocalCrashDumps({
      mkdir: (path) => void calls.push(["mkdir", path]),
      setCrashDumpsPath: (path) => void calls.push(["crashDumps", path]),
      startCrashReporter: (options) => void calls.push(["start", options]),
    }, "/data");
    assert.deepEqual(calls, [["mkdir", "/data/crashes"], ["crashDumps", "/data/crashes"], ["start", { uploadToServer: false, compress: true }]]);
    assert.equal(result.dir, "/data/crashes");
    assert.match(result.summary, /never uploaded/);
  });

  it("logs why when the reporter cannot start, without throwing", () => {
    const result = startLocalCrashDumps({
      mkdir: () => undefined,
      setCrashDumpsPath: () => undefined,
      startCrashReporter: () => { throw new Error("already started"); },
    }, "/data");
    assert.equal(result.dir, null);
    assert.match(result.summary, /^crash reports: not started: Error: already started$/);
  });
});

describe("desktop Chromium disk cache cap", () => {
  it("caps disk-cache-size at 256 MiB when unset and respects an explicit override", () => {
    assert.equal(DESKTOP_DISK_CACHE_SIZE_BYTES, 256 * 1024 * 1024);
    const switches: Array<readonly [string, string | undefined]> = [];
    applyDesktopDiskCacheCap({
      hasSwitch: () => false,
      appendSwitch: (name, value) => void switches.push([name, value]),
    });
    assert.deepEqual(switches, [["disk-cache-size", "268435456"]]);

    const skipped: Array<readonly [string, string | undefined]> = [];
    applyDesktopDiskCacheCap({
      hasSwitch: (name) => name === "disk-cache-size",
      appendSwitch: (name, value) => void skipped.push([name, value]),
    });
    assert.deepEqual(skipped, []);
  });

  it("wires disk cache cap before whenReady and starts crash reports after single-instance lock in main.ts", () => {
    const main = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    const capIdx = main.indexOf("applyDesktopDiskCacheCap(app.commandLine)");
    const readyIdx = main.indexOf("app.whenReady()");
    assert.ok(capIdx > 0 && capIdx < readyIdx, "applyDesktopDiskCacheCap must run before app.whenReady()");
    const lockIdx = main.indexOf("if (!app.requestSingleInstanceLock())");
    const crashIdx = main.indexOf("startCrashReports(");
    assert.ok(lockIdx > 0 && crashIdx > lockIdx && crashIdx < readyIdx, "startCrashReports must run after requestSingleInstanceLock() and before app.whenReady()");
    assert.match(main, /afterFirstPaint\.run\("crash-dumps prune",[\s\S]*import\("\.\/app\/localCrashDumpsPrune\.ts"\)[\s\S]*\.catch\(/u);
  });
});

describe("local crash dump pruning", () => {
  const now = Date.UTC(2026, 11, 26, 12, 0, 0);
  const hour = 60 * 60 * 1000;
  const day = 24 * hour;

  it("keeps at most 20 newest dumps, removes dumps older than 7 days, and preserves non-.dmp files", () => {
    const dir = scratch();
    const pending = join(dir, "pending");
    const completed = join(dir, "completed");
    mkdirSync(pending, { recursive: true });
    mkdirSync(completed, { recursive: true });
    writeFileSync(join(dir, "settings.dat"), "crashpad-db");
    writeFileSync(join(pending, "metadata"), "keep-me");

    // 22 recent dumps (newest 20 should survive, oldest 2 pruned) + 2 expired (>7d) dumps.
    for (let i = 0; i < 22; i++) {
      const folder = i % 2 === 0 ? pending : completed;
      writeDump(join(folder, `recent-${String(i).padStart(2, "0")}.dmp`), 1024, now - i * hour);
    }
    writeDump(join(pending, "expired-1.dmp"), 1024, now - 8 * day);
    writeDump(join(completed, "expired-2.dmp"), 1024, now - 14 * day);

    const logs: string[] = [];
    const stats = pruneLocalCrashDumps(dir, { nowMs: now, log: (line) => void logs.push(line) });
    assert.equal(stats.scanned, 24);
    assert.equal(stats.kept, 20);
    assert.equal(stats.removed, 4);
    assert.equal(stats.removedBytes, 4 * 1024);
    assert.equal(logs.length, 1);
    assert.match(logs[0]!, /pruned 4 old dump/);
    assert.equal(existsSync(join(dir, "settings.dat")), true);
    assert.equal(existsSync(join(pending, "metadata")), true);
    assert.equal(existsSync(join(pending, "recent-00.dmp")), true);
    assert.equal(existsSync(join(completed, "recent-19.dmp")), true);
    assert.equal(existsSync(join(pending, "recent-20.dmp")), false);
    assert.equal(existsSync(join(completed, "recent-21.dmp")), false);
    assert.equal(existsSync(join(pending, "expired-1.dmp")), false);
    assert.equal(existsSync(join(completed, "expired-2.dmp")), false);
  });

  it("enforces monotonic newest-first byte budget cutoff so older smaller dumps never outlive a newer evicted dump", () => {
    const dir = scratch();
    const pending = join(dir, "pending");
    mkdirSync(pending, { recursive: true });
    // Budget = 3200 bytes. Newest=1500 (kept), 2nd=2000 (1500+2000>3200 -> evicted & closes budget), 3rd=1000 (must ALSO be evicted).
    writeDump(join(pending, "a-newest.dmp"), 1500, now - hour);
    writeDump(join(pending, "b-second.dmp"), 2000, now - 2 * hour);
    writeDump(join(pending, "c-oldest.dmp"), 1000, now - 3 * hour);

    const stats = pruneLocalCrashDumps(dir, { nowMs: now, maxTotalBytes: 3200 });
    assert.equal(stats.kept, 1);
    assert.equal(stats.removed, 2);
    assert.equal(existsSync(join(pending, "a-newest.dmp")), true);
    assert.equal(existsSync(join(pending, "b-second.dmp")), false);
    assert.equal(existsSync(join(pending, "c-oldest.dmp")), false);
  });

  it("never deletes symlinks, never follows symlinked roots or subdirs, and never throws on missing directories", () => {
    const dir = scratch();
    const outside = scratch();
    const target = join(outside, "victim.dmp");
    writeDump(target, 1024, now - 30 * day);

    const pending = join(dir, "pending");
    mkdirSync(pending, { recursive: true });
    symlinkSync(target, join(pending, "link.dmp"));
    symlinkSync(outside, join(dir, "escape-dir"));

    const stats = pruneLocalCrashDumps(dir, { nowMs: now });
    assert.equal(stats.scanned, 0);
    assert.equal(stats.removed, 0);
    assert.equal(existsSync(target), true);
    assert.equal(existsSync(join(pending, "link.dmp")), true);

    // Symlinked root itself is rejected cleanly.
    const rootLink = join(scratch(), "crashes-link");
    symlinkSync(outside, rootLink);
    assert.deepEqual(pruneLocalCrashDumps(rootLink, { nowMs: now }), { scanned: 0, kept: 0, removed: 0, removedBytes: 0 });
    assert.equal(existsSync(target), true);

    // Missing directory never throws.
    assert.deepEqual(pruneLocalCrashDumps(join(dir, "does-not-exist"), { nowMs: now }), { scanned: 0, kept: 0, removed: 0, removedBytes: 0 });
  });
});
