// ademark app mode (Part 14): launches a packaged GOAT 2 desktop app the way a person does, with no debugger, reads
// the marks it writes in bench mode (apps/desktop/src/bench/) and turns each launch into numbers (marks.ts).
//
// Why no debugger: release builds ship Electron Fuses 7/7 with EnableNodeCliInspectArguments off, so neither
// --inspect nor Playwright's _electron can attach, and attaching would cost startup time anyway. Every debugger
// spelling is refused here, in the arguments and in the environment.
//
// One sample = a cold launch that runs the scenario, then a warm relaunch of the same data dir (A2). Each launch:
//   1. a fresh scratch data dir (copied from --seed-data-dir when given), HOME and TMPDIR;
//   2. the mark sink opened before the spawn: POSIX mkfifo, read end opened O_RDWR (it never blocks and never reads EOF
//      while the app connects and reconnects); Windows a named pipe this process serves;
//   3. the app's own executable spawned with an environment built from nothing but what a GUI app needs, plus
//      GOAT2_BENCH=1, GOAT2_BENCH_MARKS, GOAT2_DATA_DIR and the scenario: no GOAT2_* of this shell, no NODE_OPTIONS;
//   4. stopped with SIGTERM (a signal skips the quit prompt; the app stops the host it owns), then the app's process
//      group and the scratch host.json host's group are killed after a grace period (the host is spawned detached, so
//      it is not in the app's group); Windows taskkill /T, then /F. A process that outlives the stop fails the sample:
//      the app, the host, a pid seen in their trees at idle, or (POSIX) anything left in the app's or the host's
//      process group, such as a helper or an engine they started.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { constants, cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server, Socket } from "node:net";
import { platform, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { readForestFootprint } from "./footprint.ts";
import { type LaunchMeasures, type Mark, MarkError, MarkLineSplitter, type MarkName, measureLaunch, parseMarkLine, RELAUNCH_MARKS, SCENARIO_MARKS } from "./marks.ts";
import type { MachineProfile } from "./schema.ts";
import { type BenchMode, type BenchRunV2, measurementV2, type MetricIdV2, type MeasurementV2, parseBenchRunV2, SCHEMA_VERSION_V2 } from "./schema-v2.ts";

/** Debugger and inspector switches of Node, Electron and Chromium (inspectorGuard.ts covers the same spellings). */
export const DEBUGGER_ARG = /^--(inspect(-brk|-port|-publish-uid|-wait)?|debug(-brk|-port)?|remote-debugging-(port|pipe|address)|js-flags)(=|$)/u;
/** Variables that open an inspector or run the app's binary as plain Node. */
export const DEBUGGER_ENV: readonly string[] = ["NODE_OPTIONS", "ELECTRON_RUN_AS_NODE", "GOAT2_DEV_INSPECT"];

/** Throws when a launch would attach a debugger or inspector. */
export function assertNoDebugger(args: readonly string[], env: Readonly<Record<string, string | undefined>>): void {
  const arg = args.find((a) => DEBUGGER_ARG.test(a));
  if (arg !== undefined) throw new Error("refused: " + (arg.split("=")[0] ?? arg) + " attaches a debugger or inspector; ademark app mode never does");
  for (const name of DEBUGGER_ENV) {
    if (env[name] !== undefined) throw new Error("refused: " + name + " is set; ademark app mode never starts the app with it");
  }
}

/** What app mode starts: a packaged app's executable (no arguments), or node fake-app.ts for --dry-run. */
export interface AppTarget {
  readonly file: string;
  readonly args: readonly string[];
}

export const FAKE_APP: AppTarget = { file: process.execPath, args: [fileURLToPath(new URL("./fake-app.ts", import.meta.url))] };

/** macOS: <App>.app's CFBundleExecutable; Windows and Linux: the executable itself. */
export function resolveAppTarget(appPath: string): AppTarget {
  const path = resolve(appPath);
  if (!existsSync(path)) throw new Error("--app: " + path + " not found");
  if (path.endsWith(".app")) {
    if (platform() !== "darwin") throw new Error("--app: a .app bundle runs on macOS only");
    const out = spawnSync("/usr/bin/plutil", ["-extract", "CFBundleExecutable", "raw", "-o", "-", join(path, "Contents", "Info.plist")], { encoding: "utf8" });
    const name = out.status === 0 ? out.stdout.trim() : "";
    if (name === "" || name.includes("/")) throw new Error("--app: no CFBundleExecutable in " + path);
    return { file: join(path, "Contents", "MacOS", name), args: [] };
  }
  return { file: path, args: [] };
}

// ---------- the mark sink ----------

export interface MarkReader {
  /** The path the app opens: a FIFO (POSIX) or a named pipe (Windows). */
  readonly sinkPath: string;
  readonly marks: Mark[];
  readonly errors: string[];
  /** Called for every mark as it arrives. */
  onMark(listener: (mark: Mark) => void): void;
  close(): Promise<void>;
}

export async function openMarkReader(dir: string): Promise<MarkReader> {
  const marks: Mark[] = [];
  const errors: string[] = [];
  const listeners: Array<(mark: Mark) => void> = [];
  const feed = (splitter: MarkLineSplitter, chunk: string): void => {
    for (const line of splitter.push(chunk)) {
      try {
        const mark = parseMarkLine(line);
        marks.push(mark);
        for (const listener of listeners) listener(mark);
      } catch (error) {
        errors.push(error instanceof Error ? error.message : String(error));
      }
    }
  };
  if (platform() === "win32") {
    const sinkPath = "\\\\.\\pipe\\goat2-ademark-" + randomBytes(8).toString("hex");
    const sockets = new Set<Socket>();
    const server: Server = createServer((socket) => {
      sockets.add(socket);
      const splitter = new MarkLineSplitter();
      socket.setEncoding("utf8");
      socket.on("data", (chunk: string) => feed(splitter, chunk));
      socket.on("error", (error) => errors.push("pipe: " + error.message));
      socket.on("close", () => sockets.delete(socket));
    });
    await new Promise<void>((done, fail) => {
      server.once("error", fail);
      server.listen(sinkPath, () => done());
    });
    return {
      sinkPath, marks, errors,
      onMark: (listener) => void listeners.push(listener),
      close: async () => {
        for (const socket of sockets) socket.destroy();
        await new Promise<void>((done) => server.close(() => done()));
      },
    };
  }
  const sinkPath = join(dir, "marks.fifo");
  const made = spawnSync("mkfifo", ["-m", "600", sinkPath], { encoding: "utf8" });
  if (made.status !== 0) throw new Error("mkfifo " + sinkPath + " failed: " + (made.stderr.trim() || "exit " + made.status));
  // O_RDWR: opening never waits for a writer, and the pipe never reads EOF while the app is between writes.
  const fd = openSync(sinkPath, constants.O_RDWR | constants.O_NONBLOCK);
  const socket = new Socket({ fd, readable: true, writable: false });
  const splitter = new MarkLineSplitter();
  socket.setEncoding("utf8");
  socket.on("data", (chunk: string) => feed(splitter, chunk));
  socket.on("error", (error) => errors.push("fifo: " + error.message));
  return {
    sinkPath, marks, errors,
    onMark: (listener) => void listeners.push(listener),
    close: async () => {
      socket.destroy();
      rmSync(sinkPath, { force: true });
    },
  };
}

// ---------- one launch ----------

export interface LaunchDirs {
  readonly dataDir: string;
  readonly home: string;
  readonly tmp: string;
}

export interface LaunchOptions {
  readonly target: AppTarget;
  readonly dirs: LaunchDirs;
  readonly scenario: string;
  /** usable: stop at first-usable-window (a warm relaunch); scenario: run the scenario to its end. */
  readonly until: "usable" | "scenario";
  readonly idleMs: number;
  /** soak: the app's memory sampling interval, and how long to soak after the window is usable. */
  readonly sampleMs: number | null;
  readonly soakMs: number | null;
  readonly engine: string | null;
  readonly timeoutMs: number;
  /** How long the app, then the host it owns, get to leave after SIGTERM before they are killed (default 20 s). */
  readonly stopGraceMs?: number;
  /** Tests only: knobs for fake-app.ts (FAKE_APP_*). */
  readonly extraEnv?: Readonly<Record<string, string>>;
}

export interface LaunchResult {
  readonly spawnT: bigint;
  readonly marks: readonly Mark[];
  /** App and host process trees at idle-sample, MB; null when the scenario has no idle sample. */
  readonly atRestMb: number | null;
}

/** The environment a launch gets: built from nothing, never this shell's GOAT2_* or debugger variables. */
export function appEnv(options: LaunchOptions, sinkPath: string, hostPort: number): Record<string, string> {
  const env: Record<string, string> = {
    PATH: process.env.PATH ?? "",
    HOME: options.dirs.home,
    TMPDIR: options.dirs.tmp,
    GOAT2_DATA_DIR: options.dirs.dataDir,
    // A free port: never the channel's own, where the person's GOAT may be serving.
    GOAT2_HOST_PORT: String(hostPort),
    GOAT2_BENCH: "1",
    GOAT2_BENCH_MARKS: sinkPath,
    GOAT2_BENCH_SCENARIO: options.until === "usable" ? "startup" : options.scenario,
    GOAT2_BENCH_IDLE_MS: String(options.idleMs),
    ...(options.sampleMs !== null && options.until === "scenario" ? { GOAT2_BENCH_SAMPLE_MS: String(options.sampleMs) } : {}),
    ...(options.engine !== null ? { GOAT2_ENGINE: options.engine } : {}),
  };
  if (platform() === "win32") {
    env.USERPROFILE = options.dirs.home;
    env.APPDATA = join(options.dirs.home, "AppData", "Roaming");
    env.LOCALAPPDATA = join(options.dirs.home, "AppData", "Local");
    env.TEMP = options.dirs.tmp;
    env.TMP = options.dirs.tmp;
    for (const name of ["SYSTEMROOT", "SystemRoot", "COMSPEC", "PATHEXT", "WINDIR"]) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
  }
  if (platform() === "linux") {
    // A GUI app needs the display session; nothing else of this shell.
    for (const name of ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "XAUTHORITY"]) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
  }
  return { ...env, ...(options.extraEnv ?? {}) };
}

async function freePort(): Promise<number> {
  return await new Promise((done, fail) => {
    const server = createServer();
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address !== null ? address.port : 0;
      server.close(() => done(port));
    });
  });
}

function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** POSIX: whether any process is still in process group pgid (signal 0 to the group). */
function groupAlive(pgid: number): boolean {
  try {
    process.kill(-pgid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** The pid the scratch host.json names (the host the app started), or null. */
export function readHostPid(dataDir: string): number | null {
  try {
    const record = JSON.parse(readFileSync(join(dataDir, "host.json"), "utf8")) as { pid?: unknown };
    return typeof record.pid === "number" && Number.isInteger(record.pid) && record.pid > 0 ? record.pid : null;
  } catch {
    return null;
  }
}

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

/** Resolves with p's outcome, or false after ms; the timer is cleared either way so nothing keeps the process up. */
async function within(p: Promise<unknown>, ms: number): Promise<boolean> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<boolean>((done) => {
    timer = setTimeout(() => done(false), ms);
  });
  try {
    return await Promise.race([p.then(() => true), timeout]);
  } finally {
    clearTimeout(timer);
  }
}

async function waitGone(pids: readonly number[], ms: number): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (pids.every((pid) => !isAlive(pid))) return true;
    await sleep(50);
  }
  return pids.every((pid) => !isAlive(pid));
}

function killGroup(pid: number): void {
  if (platform() === "win32") {
    spawnSync("taskkill", ["/T", "/F", "/PID", String(pid)], { windowsHide: true });
    return;
  }
  for (const target of [-pid, pid]) {
    try {
      process.kill(target, "SIGKILL");
    } catch {
      // Already gone.
    }
  }
}

/**
 * Stops the app as a signal would (no quit prompt), lets it stop the host it owns, then kills whatever is left: the
 * app's group, the host's group, and any pid seen in their trees. Returns what was still running and had to be killed
 * after the grace period ("pid 123", "process group 456"); non-empty fails the sample.
 */
export async function stopApp(child: ChildProcess, dataDir: string, seenPids: readonly number[], graceMs: number): Promise<string[]> {
  const pid = child.pid;
  if (pid === undefined) return [];
  const hostPid = readHostPid(dataDir);
  const exited = new Promise<void>((done) => {
    if (child.exitCode !== null || child.signalCode !== null) done();
    else child.once("exit", () => done());
  });
  if (platform() === "win32") spawnSync("taskkill", ["/T", "/PID", String(pid)], { windowsHide: true });
  else {
    try {
      process.kill(pid, "SIGTERM");
    } catch {
      // Already gone.
    }
  }
  const appLeft = await within(exited, graceMs);
  if (!appLeft) killGroup(pid);
  await within(exited, 5_000);
  // The host leaves when the app that owns it does; give it the same grace.
  const others = [...new Set([...(hostPid !== null ? [hostPid] : []), ...seenPids])].filter((p) => p !== pid);
  await waitGone(others, appLeft ? graceMs : 1_000);
  const leftover = others.filter(isAlive);
  if (hostPid !== null && isAlive(hostPid)) killGroup(hostPid);
  for (const p of leftover) killGroup(p);
  await waitGone(leftover, 5_000);
  // Whatever the app or the host started in their own groups and left behind (orphans reparent, so no tree shows them).
  const groups = platform() === "win32" ? [] : [pid, ...(hostPid !== null ? [hostPid] : [])];
  const deadline = Date.now() + 2_000;
  while (Date.now() < deadline && groups.some(groupAlive)) await sleep(50);
  const strayGroups = groups.filter(groupAlive);
  for (const g of strayGroups) killGroup(g);
  return [...(appLeft ? [] : ["pid " + pid]), ...leftover.map((p) => "pid " + p), ...strayGroups.map((g) => "process group " + g)];
}

/** One launch: spawn, read marks until the launch's end, read the footprint at idle, stop and reap. */
export async function launchOnce(options: LaunchOptions): Promise<LaunchResult> {
  const reader = await openMarkReader(options.dirs.tmp);
  let atRestMb: number | null = null;
  const seenPids = new Set<number>();
  let child: ChildProcess | null = null;
  let stderrTail = "";
  let result: LaunchResult | null = null;
  let failure: Error | null = null;
  try {
    const env = appEnv(options, reader.sinkPath, await freePort());
    assertNoDebugger(options.target.args, env);
    const spawnT = process.hrtime.bigint();
    child = spawn(options.target.file, [...options.target.args], {
      env,
      cwd: options.dirs.home,
      stdio: ["ignore", "ignore", "pipe"],
      // Own process group on POSIX, so a stuck app is killed with everything it started.
      detached: platform() !== "win32",
    });
    child.stderr?.setEncoding("utf8");
    child.stderr?.on("data", (chunk: string) => {
      stderrTail = (stderrTail + chunk).slice(-4000);
    });
    const running = child;
    const done = new Promise<void>((finish, fail) => {
      const timer = setTimeout(() => fail(new Error("no end of launch within " + options.timeoutMs + " ms")), options.timeoutMs);
      let soakTimer: ReturnType<typeof setTimeout> | null = null;
      const end = (error?: Error) => {
        clearTimeout(timer);
        if (soakTimer !== null) clearTimeout(soakTimer);
        if (error === undefined) finish();
        else fail(error);
      };
      running.once("exit", (code, signal) => end(new Error("the app exited (" + (code ?? signal) + ") before the launch ended")));
      running.once("error", (error) => end(error));
      reader.onMark((mark) => {
        if (mark.mark === "scenario-error") end(new MarkError("the app reported scenario-error: " + String(mark.data.reason ?? "no reason")));
        if (mark.mark === "idle-sample" && running.pid !== undefined) {
          const hostPid = readHostPid(options.dirs.dataDir);
          const footprint = readForestFootprint([running.pid, ...(hostPid !== null ? [hostPid] : [])]);
          if (footprint === null) end(new Error("could not read the app's process tree at idle"));
          else {
            atRestMb = footprint.rssMb;
            for (const pid of footprint.descendantPids) seenPids.add(pid);
          }
        }
        if (options.until === "usable" && mark.mark === "first-usable-window") end();
        if (options.until === "scenario" && options.scenario !== "soak" && mark.mark === "scenario-done") end();
        if (options.until === "scenario" && options.scenario === "soak" && mark.mark === "first-usable-window" && options.soakMs !== null) {
          soakTimer = setTimeout(() => end(), options.soakMs);
        }
      });
    });
    await done;
    if (reader.errors.length > 0) throw new MarkError("unreadable marks: " + reader.errors.join("; "));
    result = { spawnT, marks: [...reader.marks], atRestMb };
  } catch (error) {
    const tail = stderrTail.trim().split("\n").slice(-10).join("\n");
    failure = new Error((error instanceof Error ? error.message : String(error)) + (tail ? "\napp stderr (last lines):\n" + tail : ""));
  }
  // Always stop and reap, also after a failed launch; a process that had to be killed fails the launch.
  const leftover = child !== null ? await stopApp(child, options.dirs.dataDir, [...seenPids], options.stopGraceMs ?? 20_000) : [];
  await reader.close();
  if (failure !== null) throw failure;
  if (leftover.length > 0) throw new Error("processes outlived the app's stop and were killed: " + leftover.join(", "));
  if (result === null) throw new Error("launch ended without a result");
  return result;
}

// ---------- samples and runs ----------

export interface AppBuild {
  /** A or B in an ABAB capture, null for a single build. */
  readonly label: "A" | "B" | null;
  readonly target: AppTarget;
  readonly sha: string;
}

export interface AppRunOptions {
  readonly builds: readonly AppBuild[];
  /** Samples per build. */
  readonly runs: number;
  readonly scenario: string;
  readonly idleMs: number;
  readonly sampleMs: number | null;
  readonly soakMs: number | null;
  readonly engine: string | null;
  readonly timeoutMs: number;
  readonly seedDataDir: string | null;
  readonly mode: BenchMode;
  readonly machineId: string | null;
  readonly machine: MachineProfile;
  /** Runs before every cold launch (--drop-caches). */
  readonly beforeCold?: () => void;
  readonly log: (line: string) => void;
  readonly extraEnv?: Readonly<Record<string, string>>;
}

export interface SampleMeasures {
  readonly cold: LaunchMeasures;
  readonly relaunchS: number;
  readonly atRestMb: number | null;
}

/** ABAB...: build A's sample i, then build B's sample i, so each build gets exactly runs samples. */
export function sampleOrder(buildCount: number, runs: number): Array<{ readonly build: number; readonly sample: number }> {
  const order: Array<{ build: number; sample: number }> = [];
  for (let sample = 0; sample < runs; sample += 1) for (let build = 0; build < buildCount; build += 1) order.push({ build, sample });
  return order;
}

async function sampleOnce(build: AppBuild, options: AppRunOptions): Promise<SampleMeasures> {
  const scratch = mkdtempSync(join(tmpdir(), "goat2-ademark-app-"));
  try {
    const dirs: LaunchDirs = { dataDir: join(scratch, "data"), home: join(scratch, "home"), tmp: join(scratch, "tmp") };
    if (options.seedDataDir !== null) cpSync(options.seedDataDir, dirs.dataDir, { recursive: true });
    for (const dir of [dirs.dataDir, dirs.home, dirs.tmp]) mkdirSync(dir, { recursive: true });
    const base = {
      target: build.target, dirs, scenario: options.scenario, idleMs: options.idleMs, sampleMs: options.sampleMs,
      soakMs: options.soakMs, engine: options.engine, timeoutMs: options.timeoutMs,
      ...(options.extraEnv !== undefined ? { extraEnv: options.extraEnv } : {}),
    };
    options.beforeCold?.();
    const cold = await launchOnce({ ...base, until: "scenario" });
    const coldMeasures = measureLaunch(cold.spawnT, cold.marks, SCENARIO_MARKS[options.scenario] as readonly MarkName[]);
    const warm = await launchOnce({ ...base, until: "usable" });
    const warmMeasures = measureLaunch(warm.spawnT, warm.marks, RELAUNCH_MARKS);
    return { cold: coldMeasures, relaunchS: warmMeasures.toUsableS, atRestMb: cold.atRestMb };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

const r3 = (n: number): number => Math.round(n * 1000) / 1000;

/** Builds one v2 run from a build's samples; a metric is recorded only when every sample has it. */
export function appRun(build: AppBuild, samples: readonly SampleMeasures[], options: AppRunOptions): BenchRunV2 {
  const metrics: Partial<Record<MetricIdV2, MeasurementV2>> = {};
  const put = (id: MetricIdV2, values: ReadonlyArray<number | null | undefined>): void => {
    if (values.length > 0 && values.every((v): v is number => typeof v === "number")) metrics[id] = measurementV2(values.map(r3));
  };
  put("A1_cold_start_s", samples.map((s) => s.cold.toUsableS));
  put("A2_relaunch_s", samples.map((s) => s.relaunchS));
  put("A3_thread_created_ms", samples.map((s) => s.cold.threadCreatedMs));
  put("A4_first_word_ms", samples.map((s) => s.cold.firstWordMs));
  put("A5_at_rest_mb", samples.map((s) => s.atRestMb));
  put("A5b_idle_renderer_private_mb", samples.map((s) => s.cold.rendererPrivateMb));
  put("A6_idle_cpu_pct", samples.map((s) => s.cold.appCpuPct));
  put("A8_typing_lag_p95_ms", samples.map((s) => s.cold.typingLagP95Ms));
  put("C8_key_handler_p99_ms", samples.map((s) => s.cold.keyHandlerP99Ms));
  put("A12_soak_slope_mb_per_h", samples.map((s) => s.cold.soakSlopeMbPerH));
  return parseBenchRunV2({
    schemaVersion: SCHEMA_VERSION_V2,
    sha: build.sha,
    capturedAt: new Date().toISOString(),
    mode: options.mode,
    machineId: options.machineId,
    machine: options.machine,
    harness: { kind: "app", scenario: options.scenario, order: build.label === null ? "single" : "ABAB", build: build.label, samples: samples.length },
    metrics,
  });
}

/** Takes runs samples of every build in ABAB order and returns one v2 run per build. */
export async function runApp(options: AppRunOptions): Promise<BenchRunV2[]> {
  const samples: SampleMeasures[][] = options.builds.map(() => []);
  for (const { build, sample } of sampleOrder(options.builds.length, options.runs)) {
    const b = options.builds[build] as AppBuild;
    const measured = await sampleOnce(b, options);
    (samples[build] as SampleMeasures[]).push(measured);
    const tag = b.label === null ? "" : " " + b.label;
    const extra = [
      measured.cold.firstWordMs !== undefined ? "first word " + measured.cold.firstWordMs.toFixed(1) + " ms" : null,
      measured.atRestMb !== null ? measured.atRestMb + " MB at rest" : null,
    ].filter((x) => x !== null);
    options.log("app" + tag + " " + (sample + 1) + "/" + options.runs + ": usable " + (measured.cold.toUsableS * 1000).toFixed(0) + " ms cold, " + (measured.relaunchS * 1000).toFixed(0) + " ms warm" + (extra.length > 0 ? ", " + extra.join(", ") : ""));
  }
  return options.builds.map((build, i) => appRun(build, samples[i] as SampleMeasures[], options));
}

