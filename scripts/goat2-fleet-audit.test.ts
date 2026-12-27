import { describe, test } from "node:test";
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  classifyProcessRole,
  evaluateAutoUpdateDrift,
  evaluateCpuAndStalls,
  evaluateElectronRenderer,
  evaluateHostHealth,
  evaluateMemoryDreaming,
  evaluatePenConnectivity,
  evaluateStorage,
  formatHumanReport,
  parseAutoUpdateFailures,
  parseAutoUpdateLog,
  parseDaemonLog,
  parseDesktopLog,
  parseHostJsonl,
  parseLsofFdCount,
  parsePendingL1Approval,
  parsePlainHostLog,
  parseProcLimitsNofileSoft,
  parseProcStatusThreads,
  parsePsOutput,
  parseSqlitePragmaOutput,
  parseStallsNdjson,
  parseWorktreeCleanupPreview,
  redactText,
  runFleetAudit,
  toReadonlySqliteUri,
  type AutoUpdateInput,
  type CpuStallsInput,
  type ElectronInput,
  type HostHealthInput,
  type MemoryDreamInput,
  type PenInput,
  type ProcessSample,
  type StorageInput,
} from "./goat2-fleet-audit.ts";

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;
const HOUR_MS = 3_600_000;
const DAY_MS = 24 * HOUR_MS;
const FIXED_NOW_MS = Date.parse("2026-12-26T12:00:00.000Z");
const SCRIPT_PATH = resolve(fileURLToPath(new URL("./goat2-fleet-audit.ts", import.meta.url)));

function makeProc(overrides: Partial<ProcessSample> & { role: ProcessSample["role"] }): ProcessSample {
  return {
    pid: 1001,
    ppid: 1,
    cpuPercent: 1.5,
    rssBytes: 64 * MIB,
    fdCount: 32,
    nofileSoft: 65536,
    threadCount: 16,
    ...overrides,
  };
}

describe("parsers and redaction", () => {
  test("classifyProcessRole identifies ecosystem processes and ignores unrelated ones", () => {
    assert.equal(classifyProcessRole("goat2-host", "/usr/local/bin/goat2-host serve --data-dir /x"), "goat2-host");
    assert.equal(
      classifyProcessRole("goat2-host", "/usr/local/bin/goat2-host --memory-embed-worker"),
      "memory-embed-worker",
    );
    assert.equal(classifyProcessRole("goat2-host", "goat2-host --chrome-native-host foo"), null);
    assert.equal(classifyProcessRole("goat2-pen", "goat2-pen up --foreground --service"), "goat2-pen");
    assert.equal(classifyProcessRole("goat2-dev-pen-rust", "goat2-dev-pen-rust up"), "goat2-pen");
    assert.equal(classifyProcessRole("agy_acp_server", "/x/agy_acp_server --alsologtostderr"), "antigravity-acp");
    assert.equal(classifyProcessRole("agy", "agy acp --gemini-dir /x"), "antigravity-acp");
    assert.equal(classifyProcessRole("goat2-desktop", "/opt/goat2-desktop --type=renderer"), "electron-renderer");
    assert.equal(classifyProcessRole("goat2-desktop", "/opt/goat2-desktop --type=gpu-process"), "electron-gpu");
    assert.equal(classifyProcessRole("goat2-desktop", "/opt/goat2-desktop"), "electron-main");
    assert.equal(
      classifyProcessRole("GOAT 2 (Nightly)", "/Applications/GOAT 2 (Nightly).app/Contents/MacOS/GOAT 2 (Nightly)"),
      "electron-main",
    );
    assert.equal(
      classifyProcessRole(
        "chrome_crashpad_handler",
        "/Applications/GOAT 2.app/Contents/Frameworks/Electron/chrome_crashpad_handler --database=/Users/u/.goat2/crashes",
      ),
      "chrome_crashpad_handler",
    );
    assert.equal(
      classifyProcessRole("chrome_crashpad_handler", "/Applications/Google Chrome.app/chrome_crashpad_handler"),
      null,
    );
    assert.equal(classifyProcessRole("sh", "sh -c echo goat2-activate /bin/host"), "goat2-activate");
    assert.equal(classifyProcessRole("grep", "grep goat2-host /var/log/syslog"), null);
    assert.equal(classifyProcessRole("node", "node scripts/goat2-fleet-audit.ts --home /x"), null);
  });

  test("parsePsOutput classifies Linux + macOS space-containing paths, skips selfPid, and never retains raw args", () => {
    const syntheticFlag = ["--tok", "en=fixture-secret-val"].join("");
    const psOut = [
      `  100     1  12.5 131072 /bin/goat2-host serve ${syntheticFlag}`,
      "  200   100   4.0  65536 /Applications/GOAT 2 (Nightly).app/Contents/Resources/goat2-host --memory-embed-worker",
      "  300     1   0.2  16384 /Applications/GOAT 2 (Nightly).app/Contents/Resources/goat2-pen up --foreground",
      "  400     1   1.0  90000 /Applications/GOAT 2 (Nightly).app/Contents/MacOS/GOAT 2 (Nightly)",
      "  401   400   2.0  80000 /Applications/GOAT 2 (Nightly).app/Contents/Frameworks/GOAT 2 (Nightly) Helper (Renderer).app/Contents/MacOS/GOAT 2 (Nightly) Helper (Renderer) --type=renderer",
      "  402     1   0.1   8192 /Applications/GOAT 2.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=/Users/u/.goat2/crashes",
      "  500     1   0.1  10240 GOAT 2 (Nightly)",
      "  999     1   0.1  10240 /bin/goat2-host serve",
    ].join("\n");
    const parsed = parsePsOutput(psOut, 999);
    assert.deepEqual(
      parsed.map((p) => p.role),
      ["goat2-host", "memory-embed-worker", "goat2-pen", "electron-main", "electron-renderer", "chrome_crashpad_handler", "electron-main"],
    );
    assert.equal(parsed[0]?.rssBytes, 131072 * 1024);
    assert.equal(JSON.stringify(parsed).includes("fixture-secret-val"), false);
  });

  test("parseLsofFdCount counts only numeric FDs and parseAutoUpdateFailures reads map + scalar schemas", () => {
    const lsofOut = "p123\nfcwd\nfrtd\nftxt\nfmem\nf0\nf1\nf12\nn/dev/null\n";
    assert.equal(parseLsofFdCount(lsofOut), 3);
    assert.equal(parseAutoUpdateFailures({ "server@0.1.0": 3, "desktop@0.1.0": 1 }), 3);
    assert.equal(parseAutoUpdateFailures({}), 0);
    assert.equal(parseAutoUpdateFailures(2), 2);
    assert.equal(parseAutoUpdateFailures(null), 0);
    assert.equal(toReadonlySqliteUri("/tmp/a b/c#1?x.sqlite").endsWith("/tmp/a%20b/c%231%3Fx.sqlite?mode=ro&immutable=1"), true);
  });

  test("parseProcLimitsNofileSoft and parseProcStatusThreads parse Linux /proc text", () => {
    const limits = [
      "Limit                     Soft Limit           Hard Limit           Units",
      "Max open files            512                  1048576              files",
    ].join("\n");
    assert.equal(parseProcLimitsNofileSoft(limits), 512);
    assert.equal(parseProcLimitsNofileSoft("Max open files unlimited unlimited files"), Number.MAX_SAFE_INTEGER);
    assert.equal(parseProcStatusThreads("Name:\tgoat2-host\nThreads:\t42\n"), 42);
  });

  test("parseSqlitePragmaOutput computes freelist ratio and status boundaries", () => {
    const healthy = parseSqlitePragmaOutput("search.sqlite", 20 * MIB, "2\n5000\n100\n4096\n");
    assert.equal(healthy.status, "PASS");
    assert.equal(healthy.freelistRatio, 0.02);

    const warn = parseSqlitePragmaOutput("search.sqlite", 60 * MIB, "0\n15000\n4500\n4096\n");
    assert.equal(warn.status, "WARN");

    const fail = parseSqlitePragmaOutput("remote_cards.sqlite", 140 * MIB, "0\n35000\n20000\n4096\n");
    assert.equal(fail.status, "FAIL");
    assert.equal(fail.reclaimableBytes, 20000 * 4096);

    const bad = parseSqlitePragmaOutput("search.sqlite", 1024, "not-a-number\n");
    assert.equal(bad.status, "SKIPPED");
  });

  test("parsePendingL1Approval handles single item, envelope, and malformed JSON", () => {
    const single = parsePendingL1Approval(
      JSON.stringify({ runId: "r1", at: "2026-12-25T10:00:00.000Z" }),
      FIXED_NOW_MS,
    );
    assert.equal(single.valid, true);
    assert.equal(single.itemCount, 1);
    assert.equal(single.oldestAtMs, Date.parse("2026-12-25T10:00:00.000Z"));

    const envelope = parsePendingL1Approval(
      JSON.stringify({
        items: [
          { runId: "r2", at: "2026-12-26T00:00:00.000Z", path: "USER.md" },
          { runId: "r1", at: "2026-12-24T00:00:00.000Z", path: "MEMORY.md" },
        ],
        cleanupMigration: false,
      }),
      null,
    );
    assert.equal(envelope.valid, true);
    assert.equal(envelope.itemCount, 2);
    assert.equal(envelope.oldestAtMs, Date.parse("2026-12-24T00:00:00.000Z"));

    const malformed = parsePendingL1Approval("{bad json", FIXED_NOW_MS);
    assert.equal(malformed.valid, false);
  });

  test("parseStallsNdjson filters 24h window and computes maxPollMs", () => {
    const ndjson = [
      JSON.stringify({ at: "2026-12-24T00:00:00.000Z", kind: "actor", ms: 9000, maxPollMs: 9000 }),
      JSON.stringify({ at: "2026-12-26T11:00:00.000Z", kind: "actor", ms: 400, pollMs: 400, maxPollMs: 5200 }),
      JSON.stringify({ at: "2026-12-26T11:30:00.000Z", kind: "event_loop", ms: 350 }),
      JSON.stringify({ at: "2026-12-26T11:40:00.000Z", kind: "memory_limit", ms: 0 }),
    ].join("\n");
    const s = parseStallsNdjson(ndjson, FIXED_NOW_MS);
    assert.equal(s.actorCount, 1);
    assert.equal(s.eventLoopCount, 1);
    assert.equal(s.memoryLimitCount, 1);
    assert.equal(s.maxPollMs, 5200);
  });

  test("parseHostJsonl, parsePlainHostLog, parseDaemonLog, parseDesktopLog, parseAutoUpdateLog, parseWorktreeCleanupPreview", () => {
    const hostJsonl = [
      JSON.stringify({ at: "2026-12-24T00:00:00.000Z", level: "error", category: "x", message: "panicked at old" }),
      JSON.stringify({ at: "2026-12-26T10:00:00.000Z", level: "info", category: "goat2_host::server", message: "started", fields: { pid: 4430, port: 4408 } }),
      JSON.stringify({ at: "2026-12-26T10:00:00.000Z", level: "warn", category: "goat2_host_mesh::pen_links", message: "mesh hello refused: protocol version mismatch" }),
      JSON.stringify({ at: "2026-12-26T10:01:00.000Z", level: "warn", category: "pen", message: "relay busy (4429) timeout (4408) overcap (4430) push HTTP 503" }),
      JSON.stringify({ at: "2026-12-26T10:02:00.000Z", level: "error", category: "db", message: "SQLITE_BUSY: database is locked" }),
      JSON.stringify({ at: "2026-12-26T10:03:00.000Z", level: "warn", category: "openraft::replication", message: "ReplicationCore recv RPCError: timeout" }),
      JSON.stringify({ at: "2026-12-26T10:04:00.000Z", level: "error", category: "host", message: "thread 'main' panicked at src/main.rs:1" }),
    ].join("\n");
    const h = parseHostJsonl(hostJsonl, FIXED_NOW_MS);
    assert.equal(h.helloRefusals, 1);
    assert.equal(h.count503, 1);
    assert.equal(h.count4408, 1);
    assert.equal(h.count4429, 1);
    assert.equal(h.count4430, 1);
    assert.equal(h.sqliteBusy, 1);
    assert.equal(h.openraftWarns, 1);
    assert.equal(h.panics, 1);

    const plain = parsePlainHostLog(
      "2026-12-24T00:00:00.000Z thread 'a' panicked at old\n2026-12-26T11:00:00.000Z fatal runtime error: abort\n",
      FIXED_NOW_MS,
    );
    assert.equal(plain.panics, 1);

    const daemon = parseDaemonLog(
      "2026/12/20 01:00:00 direct: accept failed: Too many open files (os error 24)\n2026/12/26 11:00:00 direct: accept failed: Too many open files (os error 24)\n2026/12/26 11:01:00 uplink: replaced (4409)\n",
      FIXED_NOW_MS,
    );
    assert.equal(daemon.emfileCount, 1);
    assert.equal(daemon.stormCount, 1);

    const desktop = parseDesktopLog(
      [
        "2026-12-24T00:00:00.000Z low-memory watchdog [warning]: renderers=0",
        "2026-12-26T11:00:00.000Z low-memory watchdog [critical] (main_rss_critical, trigger=periodic): rss=900 MiB, heap=200 MiB, renderers=0",
        "2026-12-26T11:05:00.000Z child process gone: type=Tab reason=crashed exit=11",
      ].join("\n"),
      FIXED_NOW_MS,
    );
    assert.equal(desktop.watchdogRenderersZero, 1);
    assert.equal(desktop.childProcessGone, 1);

    const upd = parseAutoUpdateLog(
      "2026-12-20T00:00:00.000Z update failed: stale; rollback failed: stale\n2026-12-26T11:00:00.000Z Service update failed: timeout\n2026-12-26T11:01:00.000Z service or host changed after stop; refusing change\n2026-12-26T11:02:00.000Z update failed: x; rollback failed: y\n",
      FIXED_NOW_MS,
    );
    assert.equal(upd.updateErrors, 2);
    assert.equal(upd.restartSecRefusals, 1);
    assert.equal(upd.rollbackFailures, 1);

    const prev = parseWorktreeCleanupPreview(
      JSON.stringify({
        id: "p1",
        planned: ["/a", "/b"],
        startedAt: FIXED_NOW_MS - 30 * HOUR_MS,
        seenAt: null,
        confirmed: false,
        entries: {
          "/a": { startedAt: FIXED_NOW_MS - 30 * HOUR_MS, seenAt: null, confirmed: false },
          "/b": { startedAt: FIXED_NOW_MS - 2 * HOUR_MS, seenAt: FIXED_NOW_MS - HOUR_MS, confirmed: false },
        },
      }),
    );
    assert.equal(prev.valid, true);
    assert.equal(prev.stuckCount, 1);
    assert.equal(prev.oldestStuckStartedAtMs, FIXED_NOW_MS - 30 * HOUR_MS);
  });

  test("redactText scrubs bearer tokens, key=value secrets, and URL credentials", () => {
    const bearerPart = ["Bear", "er fixtureVal.123"].join("");
    const kvPart = ["tok", "en=fixtureAbc123"].join("");
    const urlPart = ["https://", "demoUser", ":", "demoPass", "@relay.example.com/v1"].join("");
    const cleaned = redactText(`Authorization: ${bearerPart} ${kvPart} ${urlPart}`);
    assert.equal(cleaned.includes("fixtureVal"), false);
    assert.equal(cleaned.includes("fixtureAbc123"), false);
    assert.equal(cleaned.includes("demoPass"), false);
    assert.equal(cleaned.includes("[REDACTED]"), true);
  });
});

describe("7-dimension evaluators and threshold boundaries", () => {
  test("1. evaluateStorage PASS, WARN, FAIL thresholds", () => {
    const base: StorageInput = {
      dirBytes: {
        "providers/antigravity": 100 * MIB,
        threads: 200 * MIB,
        worktrees: 1 * GIB,
        desktop: 200 * MIB,
        "desktop/Cache": 50 * MIB,
        "cache/repo-map": 20 * MIB,
      },
      crashDumpCount: 0,
      crashDumpBytes: 0,
      sqliteDbs: [],
      sqliteCliAvailable: true,
      staleUsageLedgerJsonBytes: null,
      hasUsageLedgerSqlite: true,
    };
    assert.equal(evaluateStorage(base).status, "PASS");

    const warn = evaluateStorage({
      ...base,
      crashDumpCount: 2,
      staleUsageLedgerJsonBytes: 5 * MIB,
    });
    assert.equal(warn.status, "WARN");
    assert.equal(warn.findings.length, 2);

    const fail = evaluateStorage({
      ...base,
      dirBytes: { ...base.dirBytes, "providers/antigravity": 6 * GIB },
    });
    assert.equal(fail.status, "FAIL");
  });

  test("2. evaluatePenConnectivity enforces RLIMIT_NOFILE <= 512, EMFILE > 0, and storms", () => {
    const base: PenInput = {
      penProcesses: [makeProc({ role: "goat2-pen", fdCount: 40, nofileSoft: 65536 })],
      daemonEmfileCount: 0,
      daemonStormCount: 0,
      pushRelayPresent: true,
      pushRelayValid: true,
      pushRelayHasBaseUrl: true,
      pushRelaySealV1Enabled: true,
      hostLog503Count: 0,
      hostLog4408Count: 0,
      hostLog4429Count: 0,
      hostLog4430Count: 0,
      helloRefusalCount: 0,
    };
    assert.equal(evaluatePenConnectivity(base).status, "PASS");

    assert.equal(
      evaluatePenConnectivity({
        ...base,
        penProcesses: [makeProc({ role: "goat2-pen", fdCount: 40, nofileSoft: 512 })],
      }).status,
      "FAIL",
    );
    assert.equal(evaluatePenConnectivity({ ...base, daemonEmfileCount: 1 }).status, "FAIL");
    assert.equal(evaluatePenConnectivity({ ...base, hostLog4430Count: 1 }).status, "FAIL");
    assert.equal(evaluatePenConnectivity({ ...base, helloRefusalCount: 4 }).status, "WARN");
    assert.equal(evaluatePenConnectivity({ ...base, helloRefusalCount: 20 }).status, "FAIL");
  });

  test("3. evaluateMemoryDreaming enforces >24h pending L1 FAIL and layout checks", () => {
    const base: MemoryDreamInput = {
      nowMs: FIXED_NOW_MS,
      settingsPresent: true,
      memoryEnabled: true,
      memoryDreamEnabled: true,
      memoryDreamRequireL1Approval: false,
      pendingL1: { exists: false, valid: true, itemCount: 0, oldestAtMs: null },
      memoryMd: { exists: true, bytes: 1200, mtimeMs: FIXED_NOW_MS - 2 * DAY_MS },
      userMd: { exists: true, bytes: 800, mtimeMs: FIXED_NOW_MS - 3 * DAY_MS },
      episodic: { exists: true, dateDirCount: 5, mdShardCount: 5, legacyJsonlCount: 0, malformedEntryCount: 0 },
    };
    assert.equal(evaluateMemoryDreaming(base).status, "PASS");

    const warnPending = evaluateMemoryDreaming({
      ...base,
      memoryDreamRequireL1Approval: true,
      pendingL1: { exists: true, valid: true, itemCount: 1, oldestAtMs: FIXED_NOW_MS - 6 * HOUR_MS },
    });
    assert.equal(warnPending.status, "WARN");

    const failPending = evaluateMemoryDreaming({
      ...base,
      pendingL1: { exists: true, valid: true, itemCount: 1, oldestAtMs: FIXED_NOW_MS - 25 * HOUR_MS },
    });
    assert.equal(failPending.status, "FAIL");

    const warnStale = evaluateMemoryDreaming({
      ...base,
      memoryMd: { exists: true, bytes: 100, mtimeMs: FIXED_NOW_MS - 40 * DAY_MS },
    });
    assert.equal(warnStale.status, "WARN");
  });

  test("4. evaluateCpuAndStalls enforces maxPollMs >= 5000 FAIL and CPU spin bounds", () => {
    const base: CpuStallsInput = {
      processes: [makeProc({ role: "goat2-host", cpuPercent: 5 })],
      stalls24h: {
        actorCount: 2,
        eventLoopCount: 1,
        autoSettleCount: 0,
        memoryWarningCount: 0,
        memoryLimitCount: 0,
        pressureCount: 0,
        maxPollMs: 400,
      },
    };
    assert.equal(evaluateCpuAndStalls(base).status, "PASS");
    assert.equal(
      evaluateCpuAndStalls({ ...base, stalls24h: { ...base.stalls24h, maxPollMs: 1200 } }).status,
      "WARN",
    );
    assert.equal(
      evaluateCpuAndStalls({ ...base, stalls24h: { ...base.stalls24h, maxPollMs: 5000 } }).status,
      "FAIL",
    );
    assert.equal(
      evaluateCpuAndStalls({
        ...base,
        processes: [makeProc({ role: "antigravity-acp", cpuPercent: 95 })],
      }).status,
      "FAIL",
    );
  });

  test("5. evaluateElectronRenderer handles headless PASS and desktop WARN/FAIL", () => {
    const headless: ElectronInput = {
      desktopDirExists: false,
      mainProcesses: [],
      rendererProcesses: [],
      gpuProcesses: [],
      orphanedCrashpadCount: 0,
      localStorageBytes: 0,
      hasCardsV2: false,
      hasCardsV2Refused: false,
      watchdogRenderersZero24h: 0,
      childProcessGone24h: 0,
    };
    assert.equal(evaluateElectronRenderer(headless).status, "PASS");

    assert.equal(
      evaluateElectronRenderer({
        ...headless,
        desktopDirExists: true,
        orphanedCrashpadCount: 1,
        hasCardsV2Refused: true,
        watchdogRenderersZero24h: 4,
      }).status,
      "WARN",
    );
    assert.equal(
      evaluateElectronRenderer({
        ...headless,
        desktopDirExists: true,
        rendererProcesses: [makeProc({ role: "electron-renderer", rssBytes: 2100 * MIB })],
      }).status,
      "FAIL",
    );
  });

  test("6. evaluateHostHealth enforces embed worker >300MiB WARN / >500MiB FAIL and panics", () => {
    const base: HostHealthInput = {
      hostProcesses: [makeProc({ role: "goat2-host", rssBytes: 200 * MIB, threadCount: 32, fdCount: 120 })],
      embedWorkers: [makeProc({ role: "memory-embed-worker", rssBytes: 250 * MIB })],
      panicCount24h: 0,
      sqliteBusyCount24h: 0,
      openraftWarnCount24h: 0,
      leakedActivateShellCount: 0,
    };
    assert.equal(evaluateHostHealth(base).status, "PASS");

    assert.equal(
      evaluateHostHealth({
        ...base,
        embedWorkers: [makeProc({ role: "memory-embed-worker", rssBytes: 301 * MIB })],
      }).status,
      "WARN",
    );
    assert.equal(
      evaluateHostHealth({
        ...base,
        embedWorkers: [makeProc({ role: "memory-embed-worker", rssBytes: 501 * MIB })],
      }).status,
      "FAIL",
    );
    assert.equal(evaluateHostHealth({ ...base, panicCount24h: 1 }).status, "FAIL");
    assert.equal(evaluateHostHealth({ ...base, leakedActivateShellCount: 2 }).status, "FAIL");
  });

  test("7. evaluateAutoUpdateDrift enforces version drift, rollback failures, and seenAt=null >24h", () => {
    const base: AutoUpdateInput = {
      nowMs: FIXED_NOW_MS,
      runningVersion: "0.1.0-nightly.20261226.10",
      installedVersions: ["0.1.0-nightly.20261226.2", "0.1.0-nightly.20261226.10"],
      stableCurrentVersion: null,
      updateRollbackFailures: 0,
      updateRestartSecRefusals: 0,
      updateErrors: 0,
      autoUpdateStateFailures: 0,
      worktreePreview: { exists: false, valid: true, stuckCount: 0, oldestStuckStartedAtMs: null },
    };
    assert.equal(evaluateAutoUpdateDrift(base).status, "PASS");

    assert.equal(
      evaluateAutoUpdateDrift({ ...base, runningVersion: "0.1.0-nightly.20261226.2" }).status,
      "WARN",
    );
    assert.equal(evaluateAutoUpdateDrift({ ...base, updateRestartSecRefusals: 1 }).status, "FAIL");
    assert.equal(
      evaluateAutoUpdateDrift({
        ...base,
        worktreePreview: {
          exists: true,
          valid: true,
          stuckCount: 2,
          oldestStuckStartedAtMs: FIXED_NOW_MS - 26 * HOUR_MS,
        },
      }).status,
      "FAIL",
    );
  });
});

describe("fixture integration, read-only & secret-safety guarantees", () => {
  test("missing files in empty fixture dir degrade gracefully to PASS without creating files", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-audit-empty-"));
    try {
      const report = runFleetAudit({
        homeDir: dir,
        installPrefix: join(dir, ".local-install"),
        nowMs: FIXED_NOW_MS,
        skipLiveProcs: true,
      });
      assert.equal(report.overall, "PASS");
      assert.equal(report.counts.fail, 0);
      assert.equal(report.counts.skipped, 4);
      assert.deepEqual(readdirSync(dir), []);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("detects fixture failures, never mutates files, and never leaks host.json secrets", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-audit-fixture-"));
    try {
      mkdirSync(join(dir, "logs"), { recursive: true });
      mkdirSync(join(dir, "pen"), { recursive: true });
      mkdirSync(join(dir, "memory", ".dream"), { recursive: true });
      mkdirSync(join(dir, "memory", "episodic", "2026-12-26"), { recursive: true });
      mkdirSync(join(dir, "crashes", "pending"), { recursive: true });

      const hostJsonPath = join(dir, "host.json");
      const syntheticHostVal = "synthetic-host-auth-value-xyz";
      const syntheticRelayVal = "synthetic-relay-auth-value-abc";
      writeFileSync(
        hostJsonPath,
        JSON.stringify({
          pid: 1234,
          version: "0.1.0-nightly.20261226.1",
          token: syntheticHostVal,
          screenRelayCredential: syntheticRelayVal,
        }),
      );
      writeFileSync(
        join(dir, "memory", ".dream", "pending_l1_approval.json"),
        JSON.stringify({ runId: "dream-1", at: "2026-12-24T00:00:00.000Z" }),
      );
      writeFileSync(join(dir, "memory", "MEMORY.md"), "# Memory\n");
      utimesSync(join(dir, "memory", "MEMORY.md"), new Date(FIXED_NOW_MS - HOUR_MS), new Date(FIXED_NOW_MS - HOUR_MS));
      writeFileSync(join(dir, "memory", "episodic", "2026-12-26", "dev1.md"), "## 00:00 UTC\n");
      writeFileSync(join(dir, "pen", "daemon.log"), "direct: accept failed: Too many open files (os error 24)\n");
      writeFileSync(
        join(dir, "logs", "stalls.ndjson"),
        JSON.stringify({ at: "2026-12-26T11:50:00.000Z", kind: "actor", ms: 5500, maxPollMs: 5500 }) + "\n",
      );
      writeFileSync(join(dir, "crashes", "pending", "one.dmp"), "dmp");

      const beforeMtime = statSync(hostJsonPath).mtimeMs;
      const report = runFleetAudit({
        homeDir: dir,
        installPrefix: join(dir, ".local-install"),
        nowMs: FIXED_NOW_MS,
        skipLiveProcs: true,
      });
      const afterMtime = statSync(hostJsonPath).mtimeMs;
      assert.equal(afterMtime, beforeMtime);

      assert.equal(report.overall, "FAIL");
      assert.equal(report.checks.storage.status, "WARN");
      assert.equal(report.checks.pen.status, "FAIL");
      assert.equal(report.checks.memory.status, "FAIL");
      assert.equal(report.checks.cpuAndStalls.status, "FAIL");

      const serialized = JSON.stringify(report) + "\n" + formatHumanReport(report);
      assert.equal(serialized.includes(syntheticHostVal), false);
      assert.equal(serialized.includes(syntheticRelayVal), false);

      // CLI --json smoke check
      const cliOut = execFileSync(
        process.execPath,
        [SCRIPT_PATH, "--json", "--home", dir, "--no-live-procs"],
        { encoding: "utf8", timeout: 10_000 },
      );
      const parsedCli = JSON.parse(cliOut) as { overall: string; schemaVersion: number };
      assert.equal(parsedCli.schemaVersion, 1);
      assert.equal(parsedCli.overall, "FAIL");
      assert.equal(cliOut.includes(syntheticHostVal), false);

      // --fail-on-error exits non-zero when overall is FAIL
      assert.throws(() => {
        execFileSync(
          process.execPath,
          [SCRIPT_PATH, "--json", "--home", dir, "--no-live-procs", "--fail-on-error"],
          { encoding: "utf8", timeout: 10_000 },
        );
      });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("sqlite3 immutable readonly URI inspects WAL-mode DB without modifying mtime or creating -wal/-shm", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-audit-sqlite-"));
    try {
      const dbPath = join(dir, "search.sqlite");
      let hasSqlite = true;
      try {
        execFileSync(
          "sqlite3",
          [dbPath, "PRAGMA journal_mode=WAL; CREATE TABLE t(x TEXT); INSERT INTO t VALUES ('hello');"],
          { encoding: "utf8", timeout: 5_000 },
        );
      } catch {
        hasSqlite = false;
        writeFileSync(dbPath, "not-a-db-fallback");
      }
      assert.deepEqual(readdirSync(dir), ["search.sqlite"]);
      const before = statSync(dbPath);
      const report = runFleetAudit({
        homeDir: dir,
        installPrefix: join(dir, ".local-install"),
        nowMs: FIXED_NOW_MS,
        skipLiveProcs: true,
      });
      const after = statSync(dbPath);
      assert.equal(after.mtimeMs, before.mtimeMs);
      assert.equal(after.size, before.size);
      assert.deepEqual(readdirSync(dir), ["search.sqlite"]);
      const searchDb = report.checks.storage.metrics.sqliteDbs.find((d) => d.name === "search.sqlite");
      assert.equal(searchDb?.exists, true);
      if (hasSqlite) {
        assert.equal(searchDb?.status, "PASS");
        assert.equal(typeof searchDb?.pageCount, "number");
      } else {
        assert.equal(searchDb?.status, "SKIPPED");
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
