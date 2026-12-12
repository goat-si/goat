// ademark app mode: the mark wire, what one launch's marks measure, the no-debugger launch and the whole path against
// fake-app.ts (which decides bench mode and writes marks through the desktop app's own benchConfig.ts / benchSink.ts).
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";

import { BENCH_MARK_NAMES } from "../../../apps/desktop/src/bench/benchSink.ts";
import { appEnv, assertNoDebugger, FAKE_APP, launchOnce, type LaunchDirs, type LaunchOptions, readHostPid, runApp, sampleOrder } from "./app.ts";
import {
  CALIBRATION_SLACK_NS,
  checkClockCalibration,
  type Mark,
  MARK_NAMES,
  MarkLineSplitter,
  measureLaunch,
  msBetween,
  NS_PER_MS,
  parseMarkLine,
  SCENARIO_MARKS,
} from "./marks.ts";

const work = mkdtempSync(join(tmpdir(), "goat2-ademark-app-test-"));
after(() => rmSync(work, { recursive: true, force: true }));
let seq = 0;
function dirs(): LaunchDirs {
  const root = join(work, String((seq += 1)));
  const d = { dataDir: join(root, "data"), home: join(root, "home"), tmp: join(root, "tmp") };
  for (const dir of Object.values(d)) mkdirSync(dir, { recursive: true });
  return d;
}

const isAlive = (pid: number): boolean => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

const mark = (name: Mark["mark"], t: bigint, data: Record<string, unknown> = {}): Mark => ({ mark: name, t, pid: 42, data });

describe("mark wire", () => {
  it("the harness reads exactly the marks the desktop app writes", () => {
    assert.deepEqual([...MARK_NAMES], [...BENCH_MARK_NAMES]);
  });

  it("parses a line and refuses unknown marks, keys, versions and non-decimal times", () => {
    const m = parseMarkLine('{"v":1,"mark":"first-word","t":"9223372036854775807123","pid":7,"data":{"sinceSendMs":12.5}}');
    assert.equal(m.t, 9223372036854775807123n, "t stays exact past 2^63");
    assert.deepEqual(m.data, { sinceSendMs: 12.5 });
    assert.throws(() => parseMarkLine('{"v":1,"mark":"debugger-attached","t":"1","pid":7}'), /unknown mark/u);
    assert.throws(() => parseMarkLine('{"v":2,"mark":"send","t":"1","pid":7}'), /v: expected 1/u);
    assert.throws(() => parseMarkLine('{"v":1,"mark":"send","t":1,"pid":7}'), /t is not a decimal string/u);
    assert.throws(() => parseMarkLine('{"v":1,"mark":"send","t":"1","pid":7,"argv":[]}'), /unknown key argv/u);
    assert.throws(() => parseMarkLine("not json"), /not JSON/u);
  });

  it("splits a byte stream into whole lines", () => {
    const s = new MarkLineSplitter();
    assert.deepEqual(s.push('{"a":1}\n{"b"'), ['{"a":1}']);
    assert.deepEqual(s.push(':2}\n\n'), ['{"b":2}']);
  });

  it("time differences are exact in BigInt, however long the machine has been up", () => {
    const up = 400n * 24n * 3600n * 1_000_000_000n; // 400 days of uptime in ns: past 2^53
    assert.equal(msBetween(up, up + 1_234_567n), 1.234567);
  });
});

describe("one launch's measures", () => {
  const spawnT = 10_000n * NS_PER_MS;
  const startup = (extra: Mark[] = [], uptimeMs = 30): Mark[] => [
    mark("process-start", spawnT + 40n * NS_PER_MS, { uptimeMs }),
    mark("ready-to-show", spawnT + 600n * NS_PER_MS),
    mark("first-usable-window", spawnT + 1_250n * NS_PER_MS),
    ...extra,
    mark("idle-sample", spawnT + 61_300n * NS_PER_MS, { idleMs: 60_000, rendererPrivateKb: 153_600, appCpuPct: 0.21, appWorkingSetKb: 400_000 }),
    mark("scenario-done", spawnT + 61_301n * NS_PER_MS),
  ];

  it("A1 runs from the harness's spawn to first-usable-window; idle gives A5b and A6", () => {
    const m = measureLaunch(spawnT, startup(), SCENARIO_MARKS.startup!);
    assert.equal(m.toUsableS, 1.25);
    assert.equal(m.rendererPrivateMb, 150);
    assert.equal(m.appCpuPct, 0.21);
  });

  it("first-word: A3/A4 and the keystroke percentiles come from the renderer's own durations", () => {
    const handlerMs = Array.from({ length: 100 }, (_, i) => (i + 1) / 10); // 0.1 .. 10 ms
    const frameMs = Array.from({ length: 100 }, (_, i) => i + 1);
    const m = measureLaunch(spawnT, startup([
      mark("send", spawnT + 2_000n * NS_PER_MS),
      // Receipt times in t are deliberately far off: the measures must come from data.
      mark("thread-created", spawnT + 9_000n * NS_PER_MS, { sinceSendMs: 74.5 }),
      mark("first-word", spawnT + 9_001n * NS_PER_MS, { sinceSendMs: 231 }),
      mark("key-timings", spawnT + 9_002n * NS_PER_MS, { handlerMs, frameMs, missed: 0 }),
    ]), SCENARIO_MARKS["first-word"]!);
    assert.equal(m.threadCreatedMs, 74.5);
    assert.equal(m.firstWordMs, 231);
    assert.equal(m.typingLagP95Ms, 95);
    assert.equal(m.keyHandlerP99Ms, 9.9);
  });

  it("fails a launch that lost a mark the scenario needs, or that reported an error", () => {
    assert.throws(() => measureLaunch(spawnT, startup(), SCENARIO_MARKS["first-word"]!), /missing mark send/u);
    assert.throws(() => measureLaunch(spawnT, [...startup(), mark("scenario-error", spawnT, { reason: "composer not usable" })], SCENARIO_MARKS.startup!), /composer not usable/u);
    assert.throws(
      () => measureLaunch(spawnT, startup([mark("key-timings", spawnT, { handlerMs: [], frameMs: [], missed: 3 })]), SCENARIO_MARKS.typing!),
      /no keystrokes were timed/u,
    );
  });

  it("clock calibration: the app's process must begin at or after the spawn (50 ms slack), never before", () => {
    assert.doesNotThrow(() => checkClockCalibration(spawnT, startup([], 40 + Number(CALIBRATION_SLACK_NS / NS_PER_MS))));
    assert.throws(() => checkClockCalibration(spawnT, startup([], 200)), /clock calibration miss: the app's process began 160\.0 ms before the spawn/u);
    assert.throws(() => checkClockCalibration(spawnT + 50n * NS_PER_MS, startup()), /clock calibration miss: process-start is 10\.0 ms before the spawn/u);
  });

  it("soak: A12 is the Theil-Sen slope of the app's working set, MB per hour", () => {
    const hour = 3_600_000n * NS_PER_MS;
    const samples = Array.from({ length: 7 }, (_, i) =>
      mark("mem-sample", spawnT + (BigInt(i) * hour) / 6n, { appWorkingSetKb: (300 + (i * 20) / 6 + (i === 3 ? 150 : 0)) * 1024 }));
    const m = measureLaunch(spawnT, [...startup().slice(0, 3), ...samples], SCENARIO_MARKS.soak!);
    assert.ok(Math.abs((m.soakSlopeMbPerH ?? 0) - 20) < 1e-6, String(m.soakSlopeMbPerH));
  });
});

describe("no debugger", () => {
  for (const arg of ["--inspect", "--inspect=0", "--inspect-brk=9229", "--inspect-port=1", "--remote-debugging-port=9222", "--remote-debugging-pipe", "--js-flags=--expose-gc", "--debug"]) {
    it("refuses " + arg, () => assert.throws(() => assertNoDebugger(["app", arg], {}), /attaches a debugger or inspector/u));
  }
  for (const name of ["NODE_OPTIONS", "ELECTRON_RUN_AS_NODE", "GOAT2_DEV_INSPECT"]) {
    it("refuses " + name, () => assert.throws(() => assertNoDebugger([], { [name]: "1" }), new RegExp(name + " is set", "u")));
  }

  it("builds the app's environment from nothing: no variable of this shell but PATH reaches it", () => {
    const saved = { ...process.env };
    process.env.NODE_OPTIONS = "--inspect";
    process.env.GOAT2_HOST_TOKEN = "secret";
    process.env.ELECTRON_RUN_AS_NODE = "1";
    try {
      const options: LaunchOptions = { target: FAKE_APP, dirs: dirs(), scenario: "first-word", until: "scenario", idleMs: 60_000, sampleMs: null, soakMs: null, engine: "fake", timeoutMs: 1 };
      const env = appEnv(options, "/tmp/x.fifo", 45678);
      assert.doesNotThrow(() => assertNoDebugger(FAKE_APP.args, env));
      for (const name of ["NODE_OPTIONS", "GOAT2_HOST_TOKEN", "ELECTRON_RUN_AS_NODE"]) assert.equal(env[name], undefined, name);
      assert.equal(env.GOAT2_BENCH, "1");
      assert.equal(env.GOAT2_BENCH_SCENARIO, "first-word");
      assert.equal(env.GOAT2_HOST_PORT, "45678");
      assert.equal(env.GOAT2_ENGINE, "fake");
      assert.equal(appEnv({ ...options, until: "usable" }, "/tmp/x.fifo", 1).GOAT2_BENCH_SCENARIO, "startup", "a warm relaunch only starts up");
    } finally {
      process.env = saved;
    }
  });
});

describe("ABAB order", () => {
  it("each build gets the same number of samples, interleaved", () => {
    assert.deepEqual(sampleOrder(2, 3).map((s) => (s.build === 0 ? "A" : "B") + s.sample).join(" "), "A0 B0 A1 B1 A2 B2");
    assert.deepEqual(sampleOrder(1, 2).map((s) => s.build), [0, 0]);
  });
});

describe("app launches against fake-app.ts", { skip: process.platform === "win32" ? "POSIX FIFO path; the named pipe is exercised on Windows runs" : false }, () => {
  const base = (d: LaunchDirs, extraEnv: Record<string, string> = {}): LaunchOptions => ({
    target: FAKE_APP, dirs: d, scenario: "first-word", until: "scenario", idleMs: 50, sampleMs: null, soakMs: null, engine: null, timeoutMs: 20_000, extraEnv,
  });

  it("runs a first-word launch through a FIFO, reads the footprint at idle, then stops the app and the host it started", async () => {
    const d = dirs();
    const result = await launchOnce(base(d));
    const m = measureLaunch(result.spawnT, result.marks, SCENARIO_MARKS["first-word"]!);
    assert.ok(m.toUsableS > 0 && m.toUsableS < 20);
    assert.equal(m.firstWordMs, 142.25);
    assert.ok((result.atRestMb ?? 0) > 0, "app and host trees were read at idle");
    const hostPid = readHostPid(d.dataDir);
    assert.ok(hostPid !== null, "the fake host wrote host.json");
    assert.equal(isAlive(hostPid), false, "the app's host is gone after the stop");
    assert.equal(existsSync(join(d.tmp, "marks.fifo")), false, "the FIFO is removed");
  });

  it("kills a host the app left behind and fails the launch", async () => {
    const d = dirs();
    await assert.rejects(() => launchOnce({ ...base(d, { FAKE_APP_LEAVE_HOST: "1" }), stopGraceMs: 1_000 }), /processes outlived the app's stop and were killed: pid \d+/u);
    const hostPid = readHostPid(d.dataDir);
    assert.ok(hostPid !== null);
    assert.equal(isAlive(hostPid), false);
  });

  it("kills what the app left in its own process group after a clean exit, and fails the launch", async () => {
    // A generous grace: the app leaves on SIGTERM in milliseconds, and only a clean exit leaves the stray to find.
    await assert.rejects(
      () => launchOnce({ ...base(dirs(), { FAKE_APP_STRAY: "1" }), until: "usable", stopGraceMs: 10_000 }),
      /processes outlived the app's stop and were killed: process group \d+/u,
    );
  });

  it("a refused launch closes its mark reader, so nothing keeps the harness up", async () => {
    const target = { file: process.execPath, args: ["--inspect=0"] };
    await assert.rejects(() => launchOnce({ ...base(dirs()), target }), /refused: --inspect attaches a debugger/u);
  });

  it("a lost mark and a clock calibration miss fail the sample", async () => {
    const lost = await launchOnce(base(dirs(), { FAKE_APP_SKIP_MARK: "first-word" }));
    assert.throws(() => measureLaunch(lost.spawnT, lost.marks, SCENARIO_MARKS["first-word"]!), /missing mark first-word/u);
    const skewed = await launchOnce(base(dirs(), { FAKE_APP_LATE_START_MS: "5000" }));
    assert.throws(() => measureLaunch(skewed.spawnT, skewed.marks, SCENARIO_MARKS["first-word"]!), /clock calibration miss/u);
  });

  it("the app refuses bench mode on a regular file, which it never writes to", async () => {
    const d = dirs();
    const plain = join(d.tmp, "plain.ndjson");
    writeFileSync(plain, "");
    await assert.rejects(() => launchOnce(base(d, { GOAT2_BENCH_MARKS: plain })), /the app exited \(2\) before the launch ended/u);
  });

  it("an ABAB dry run writes one schema v2 run per build, each with its own samples", async () => {
    const runs = await runApp({
      builds: [{ label: "A", target: FAKE_APP, sha: "0".repeat(40) }, { label: "B", target: FAKE_APP, sha: "0".repeat(40) }],
      runs: 2, scenario: "typing", idleMs: 30, sampleMs: null, soakMs: null, engine: null, timeoutMs: 20_000, seedDataDir: null,
      mode: "trend", machineId: null, machine: { os: "x", osRelease: "x", arch: "x", cpuModel: "x", cpuCount: 1, memoryMb: 1 }, log: () => undefined,
    });
    assert.deepEqual(runs.map((r) => [r.harness.order, r.harness.build, r.harness.samples]), [["ABAB", "A", 2], ["ABAB", "B", 2]]);
    for (const run of runs) {
      assert.equal(run.metrics.A1_cold_start_s?.samples.length, 2);
      assert.equal(run.metrics.A2_relaunch_s?.samples.length, 2);
      assert.equal(run.metrics.C8_key_handler_p99_ms?.value, 0.8);
      assert.equal(run.metrics.A8_typing_lag_p95_ms?.value, 12);
      assert.equal(run.metrics.A4_first_word_ms, undefined, "typing sends nothing");
    }
  });

  it("a soak dry run measures A12", async () => {
    const [run] = await runApp({
      builds: [{ label: null, target: FAKE_APP, sha: "0".repeat(40) }],
      runs: 1, scenario: "soak", idleMs: 30, sampleMs: 15, soakMs: 400, engine: null, timeoutMs: 20_000, seedDataDir: null,
      mode: "trend", machineId: null, machine: { os: "x", osRelease: "x", arch: "x", cpuModel: "x", cpuCount: 1, memoryMb: 1 }, log: () => undefined,
    });
    const slope = run?.metrics.A12_soak_slope_mb_per_h?.value;
    assert.ok(slope !== undefined && slope > 0, String(slope));
  });
});

