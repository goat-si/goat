import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import type { BenchSink } from "./benchSink.ts";
import {
  BENCH_TYPING_TEXT,
  type BenchCommand,
  type BenchInputEvent,
  createDesktopBench,
  type DesktopBenchPorts,
  folderIdOf,
  parseBenchRendererReport,
  startDesktopBench,
} from "./desktopBench.ts";
import { liveHostPidOf } from "./liveHost.ts";

interface Harness {
  readonly marks: Array<{ mark: string; t: string; data: Record<string, unknown> }>;
  readonly commands: BenchCommand[];
  readonly inputs: BenchInputEvent[];
  readonly logs: string[];
  metricsReads: number;
  /** Runs every timer due so far, in order (a fake clock). */
  flush(): void;
  readonly ports: DesktopBenchPorts;
  readonly win: { id: number; isDestroyed(): boolean; send(c: BenchCommand): void; sendInput(e: BenchInputEvent): void };
}

function harness(scenario: "startup" | "first-word" | "typing" | "soak", now = 1_000n): Harness {
  const marks: Harness["marks"] = [];
  const timers: Array<() => void> = [];
  const h = {
    marks, commands: [] as BenchCommand[], inputs: [] as BenchInputEvent[], logs: [] as string[], metricsReads: 0,
    flush() {
      for (let guard = 0; timers.length > 0 && guard < 10_000; guard += 1) (timers.shift() as () => void)();
    },
  } as Harness;
  let clock = now;
  const sink: BenchSink = { write: (line) => void marks.push(JSON.parse(line)), close: () => undefined, failed: false };
  (h as { ports: DesktopBenchPorts }).ports = {
    config: { sinkPath: "/x", scenario, idleMs: 60_000, sampleMs: scenario === "soak" ? 1_000 : null },
    sink,
    now: () => (clock += 1_000_000n),
    pid: 77,
    uptimeMs: () => 412.5,
    appMetrics: () => {
      h.metricsReads += 1;
      return [{ workingSetKb: 200_000, cpuPct: 0.1 }, { workingSetKb: 150_000, cpuPct: 0.05 }];
    },
    setTimer: (run) => void timers.push(run),
    log: (line) => void h.logs.push(line),
  };
  (h as { win: Harness["win"] }).win = { id: 9, isDestroyed: () => false, send: (c) => void h.commands.push(c), sendInput: (e) => void h.inputs.push(e) };
  return h;
}

const names = (h: Harness) => h.marks.map((m) => m.mark);

describe("desktop bench: zero overhead when off", () => {
  it("startDesktopBench does nothing at all without bench variables: no config, no sink, no log", () => {
    let opened = 0;
    const logs: string[] = [];
    const bench = startDesktopBench({ HOME: "/home/u", GOAT2_DATA_DIR: "/tmp/x" }, {
      defaultDataDirs: ["/home/u/.goat2"], platform: "darwin", log: (l) => void logs.push(l),
      ports: harness("startup").ports, openSink: () => { opened += 1; throw new Error("never"); },
    });
    assert.equal(bench, null);
    assert.equal(opened, 0);
    assert.deepEqual(logs, []);
  });

  it("a refused config or sink leaves bench mode off and says why", () => {
    const logs: string[] = [];
    let opened = 0;
    const context = (env: Record<string, string>) => startDesktopBench(env, {
      defaultDataDirs: ["/home/u/.goat2"], platform: "darwin", log: (l) => void logs.push(l), ports: harness("startup").ports,
      openSink: () => { opened += 1; throw new Error("/tmp/m is not a FIFO"); },
      folderId: (path) => path,
    });
    assert.equal(context({ GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/m", GOAT2_DATA_DIR: "/home/u/.goat2" }), null);
    assert.equal(opened, 0, "a refused config never opens the sink");
    assert.equal(context({ GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/m", GOAT2_DATA_DIR: "/tmp/run" }), null);
    assert.deepEqual(logs, ["bench: refused: bench mode never runs in a channel's own data folder", "bench: refused: /tmp/m is not a FIFO"]);
  });

  it("refuses a data folder a running host serves, before opening the sink", () => {
    const logs: string[] = [];
    let opened = 0;
    const bench = startDesktopBench({ GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/m", GOAT2_DATA_DIR: "/tmp/live" }, {
      defaultDataDirs: ["/home/u/.goat2"], platform: "darwin", log: (l) => void logs.push(l), ports: harness("startup").ports,
      openSink: () => { opened += 1; throw new Error("never"); },
      liveHostPid: (dataDir) => (dataDir === "/tmp/live" ? 4321 : null),
      folderId: (path) => path,
    });
    assert.equal(bench, null);
    assert.equal(opened, 0);
    assert.deepEqual(logs, ["bench: refused: a running host (pid 4321) already serves GOAT2_DATA_DIR"]);
  });

  it("compares folders, not spellings: a symlink to a channel's own data folder, or a missing folder, is refused", () => {
    const root = mkdtempSync(join(tmpdir(), "goat2-bench-folder-"));
    try {
      const own = join(root, ".goat2");
      mkdirSync(own);
      symlinkSync(own, join(root, "innocent-looking"));
      const scratch = join(root, "scratch");
      mkdirSync(scratch);
      const logs: string[] = [];
      let opened = 0;
      const start = (dataDir: string) => startDesktopBench({ GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/m", GOAT2_DATA_DIR: dataDir }, {
        defaultDataDirs: [own], platform: "linux", log: (l) => void logs.push(l), ports: harness("startup").ports,
        openSink: () => { opened += 1; throw new Error("sink reached"); },
      });
      assert.equal(start(join(root, "innocent-looking")), null);
      assert.equal(start(join(root, "missing")), null);
      assert.equal(opened, 0, "neither reaches the sink");
      assert.equal(start(scratch), null);
      assert.deepEqual(logs, [
        "bench: refused: GOAT2_DATA_DIR is a channel's own data folder",
        "bench: refused: GOAT2_DATA_DIR does not exist",
        "bench: refused: sink reached",
      ]);
      assert.equal(folderIdOf(join(root, "innocent-looking")), folderIdOf(own));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("liveHostPidOf reads host.json and checks the pid is alive", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-bench-live-"));
    try {
      assert.equal(liveHostPidOf(dir), null, "no host.json");
      writeFileSync(join(dir, "host.json"), JSON.stringify({ pid: process.pid }));
      assert.equal(liveHostPidOf(dir), process.pid);
      writeFileSync(join(dir, "host.json"), JSON.stringify({ pid: 2 ** 22 + 12345 }));
      assert.equal(liveHostPidOf(dir), null, "a dead pid");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("desktop bench: scenarios", () => {
  it("typing: types the long text without sending, then flushes the key timings", () => {
    const h = harness("typing");
    const bench = createDesktopBench(h.ports);
    bench.attachWindow(h.win);
    bench.rendererReport(9, { kind: "usable" });
    bench.rendererReport(9, { kind: "focused", ok: true, reason: "" });
    h.flush();
    assert.equal(h.inputs.length, [...BENCH_TYPING_TEXT].length * 3);
    assert.ok(!h.inputs.some((e) => e.keyCode === "Enter"));
    assert.deepEqual(h.commands, [{ op: "focus-composer" }, { op: "flush-keys" }]);
    assert.ok(!names(h).includes("send"));
  });

  it("a composer that is not usable, or a failed probe, ends the scenario with scenario-error", () => {
    const h = harness("first-word");
    const bench = createDesktopBench(h.ports);
    bench.attachWindow(h.win);
    bench.rendererReport(9, { kind: "usable" });
    bench.rendererReport(9, { kind: "focused", ok: false, reason: "no composer on screen" });
    assert.deepEqual(h.marks.at(-1)?.data, { reason: "composer not usable: no composer on screen" });
    assert.equal(h.inputs.length, 0, "nothing is typed anywhere else");
    const p = harness("startup");
    const b2 = createDesktopBench(p.ports);
    b2.attachWindow(p.win);
    b2.rendererReport(9, { kind: "probe-error", reason: "getProcessMemoryInfo failed" });
    assert.equal(p.marks.at(-1)?.mark, "scenario-error");
  });

  it("takes reports only from the window it drives, and only well-formed ones", () => {
    const h = harness("startup");
    const bench = createDesktopBench(h.ports);
    bench.rendererReport(9, { kind: "usable" });
    assert.deepEqual(names(h), ["process-start"], "nothing before a window is attached");
    bench.attachWindow(h.win);
    bench.attachWindow({ ...h.win, id: 10 });
    bench.rendererReport(10, { kind: "usable" });
    assert.deepEqual(names(h), ["process-start"], "a second window is not driven");
    bench.rendererReport(9, { kind: "usable", extra: "ignored" });
    assert.deepEqual(names(h), ["process-start", "first-usable-window"]);
    bench.rendererReport(9, { kind: "thread-created", sinceSendMs: -1 });
    assert.deepEqual(h.logs, ["bench: dropped a malformed renderer report"]);
  });

  it("parses only the closed report kinds with numeric data", () => {
    assert.equal(parseBenchRendererReport({ kind: "first-word", sinceSendMs: Number.NaN }), null);
    assert.equal(parseBenchRendererReport({ kind: "key-timings", handlerMs: ["1"], frameMs: [], missed: 0 }), null);
    assert.equal(parseBenchRendererReport({ kind: "key-timings", handlerMs: new Array(10_001).fill(1), frameMs: [], missed: 0 }), null);
    assert.equal(parseBenchRendererReport({ kind: "eval", code: "x" }), null);
    assert.equal(parseBenchRendererReport("usable"), null);
    assert.deepEqual(parseBenchRendererReport({ kind: "focused", ok: false, reason: "x".repeat(500) }), { kind: "focused", ok: false, reason: "x".repeat(200) });
  });
});
