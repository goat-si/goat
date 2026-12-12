#!/usr/bin/env node
// A stand-in GOAT 2 desktop app for ademark app mode --dry-run and the harness tests: it measures nothing about GOAT.
// It runs the parts of the real app's bench mode the harness depends on, through the app's own code where it can:
//   - bench mode is decided by apps/desktop/src/bench/benchConfig.ts and the marks go through benchSink.ts, so a dry
//     run proves the FIFO / named pipe handshake the packaged app does;
//   - it starts a "host" child detached (its own process group, as hostSupervisor.ts does), which writes
//     <GOAT2_DATA_DIR>/host.json with its pid and leaves when its stdin closes (an app-owned host);
//   - it writes the marks of its scenario with process.hrtime.bigint(), sending renderer durations as data;
//   - on SIGTERM it closes the host's stdin, waits for it and exits, as the app's quit path does.
// Test knobs: FAKE_APP_SKIP_MARK=<name> leaves one mark out; FAKE_APP_LEAVE_HOST=1 exits on SIGTERM without stopping
// the host, and the host then outlives it; FAKE_APP_STRAY=1 leaves a child in the app's process group that outlives
// it; FAKE_APP_LATE_START_MS backdates process-start's uptime (a clock calibration miss).
import { spawn } from "node:child_process";
import { join } from "node:path";

import { benchConfigFromEnv } from "../../../apps/desktop/src/bench/benchConfig.ts";
import { type BenchMarkData, type BenchMarkName, formatBenchMark, openBenchSink } from "../../../apps/desktop/src/bench/benchSink.ts";

const result = benchConfigFromEnv(process.env, { defaultDataDirs: ["/nonexistent/fake-app-default"], platform: process.platform });
if (result === null || "refused" in result) {
  process.stderr.write("fake-app: bench mode " + (result === null ? "not asked for" : "refused: " + result.refused) + "\n");
  process.exit(2);
}
const config = result.config;
const dataDir = process.env.GOAT2_DATA_DIR as string;
let sink: ReturnType<typeof openBenchSink>;
try {
  sink = openBenchSink(config.sinkPath, process.platform, (line) => process.stderr.write(line + "\n"));
} catch (error) {
  process.stderr.write("fake-app: bench mode refused: " + (error instanceof Error ? error.message : String(error)) + "\n");
  process.exit(2);
}
const skip = process.env.FAKE_APP_SKIP_MARK ?? "";
const lateStartMs = Number(process.env.FAKE_APP_LATE_START_MS ?? "0");
const mark = (name: BenchMarkName, data: BenchMarkData = {}): void => {
  if (name !== skip) sink.write(formatBenchMark(name, process.hrtime.bigint(), process.pid, data));
};
mark("process-start", { uptimeMs: process.uptime() * 1000 + lateStartMs });

const host = spawn(
  process.execPath,
  [
    "-e",
    "require('node:fs').writeFileSync(process.argv[1], JSON.stringify({ pid: process.pid })); process.stdin.resume(); " +
      "process.stdin.on('end', () => { if (process.env.FAKE_APP_LEAVE_HOST === '1') setInterval(() => {}, 60000); else process.exit(0); });",
    join(dataDir, "host.json"),
  ],
  { stdio: ["pipe", "ignore", "inherit"], detached: process.platform !== "win32" },
);
host.stdin.on("error", () => {});
if (process.env.FAKE_APP_STRAY === "1") spawn(process.execPath, ["-e", "setInterval(() => {}, 60000)"], { stdio: "ignore" }).unref();

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
let stopping = false;
process.on("SIGTERM", () => {
  if (stopping) return;
  stopping = true;
  if (process.env.FAKE_APP_LEAVE_HOST === "1") process.exit(0);
  host.once("exit", () => process.exit(0));
  host.stdin.end();
});

async function main(): Promise<void> {
  await sleep(20);
  mark("ready-to-show");
  await sleep(20);
  mark("first-usable-window");
  if (config.scenario === "first-word" || config.scenario === "typing") {
    const keys = config.scenario === "typing" ? 40 : 8;
    if (config.scenario === "first-word") {
      mark("send");
      mark("thread-created", { sinceSendMs: 31.5 });
      mark("first-word", { sinceSendMs: 142.25 });
    }
    mark("key-timings", {
      handlerMs: Array.from({ length: keys }, (_, i) => 0.4 + (i % 5) * 0.1),
      frameMs: Array.from({ length: keys }, (_, i) => 9 + (i % 4)),
      missed: 0,
    });
  }
  if (config.scenario === "soak") {
    for (let i = 0; !stopping; i += 1) {
      mark("mem-sample", { appWorkingSetKb: 300 * 1024 + i * 16 });
      await sleep(config.sampleMs ?? 1000);
    }
    return;
  }
  await sleep(config.idleMs);
  mark("idle-sample", { idleMs: config.idleMs, rendererPrivateKb: 98_304, appCpuPct: 0.12, appWorkingSetKb: 310 * 1024 });
  mark("scenario-done");
  // Stay up until the harness stops this app, as the real one does.
  setInterval(() => {}, 60_000);
}

void main();

