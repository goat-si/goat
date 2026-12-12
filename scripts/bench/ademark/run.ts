#!/usr/bin/env node
// ademark runner: clean-machine preflight, goat2-host cold-boot timing and the before/after diff.
//
//   node scripts/bench/ademark/run.ts --mode preflight [--path <dir>] [--min-free-gb 40] [--max-swap-mb 0]
//     [--max-background-cores 0.1] [--cpu-window-ms 5000] [--json <file>]
//   node scripts/bench/ademark/run.ts --mode host-boot --host-binary <goat2-host> --sha <40 hex> [--runs 5]
//     [--timeout-ms 60000] [--settle-ms 1000] [--engine fake|codex] [--drop-caches] [--official] [--out <run.json>]
//     [--merge]
//   node scripts/bench/ademark/run.ts --mode host-boot --dry-run [--runs 3] [--out <run.json>]
//   node scripts/bench/ademark/run.ts --mode diff --before <run.json> --after <run.json> [diff.ts options]
//   node scripts/bench/ademark/run.ts --mode app --app <packaged app> --sha <40 hex> [--scenario first-word] [--runs 7]
//     [--app-b <packaged app> --sha-b <40 hex> --out-b <run.json>] [--idle-ms 60000] [--sample-ms 60000]
//     [--soak-minutes 60] [--engine fake|codex] [--seed-data-dir <dir>] [--timeout-ms <n>] [--drop-caches]
//     [--official] [--machine <machines.json id>] [--out <run.json>] [--gate]
//   node scripts/bench/ademark/run.ts --mode app --dry-run [--ab] [--scenario first-word] [--runs 2] [--out <run.json>]
//   node scripts/bench/ademark/run.ts --mode gate --run <v2 run.json> [--compare <B run.json>] [gate.ts options]
//
// preflight exits 0 when the machine is ready and 1 when it is not. host-boot runs the host the way the desktop app
// does (apps/desktop/src/hostSupervisor.ts): it times spawn -> the JSON start line on stdout (H1) and spawn -> the
// first /health 200 on the announced port (H2), waits --settle-ms, reads the RSS of the host's process tree (H3) and
// how many processes run under it (H4), each run in a fresh scratch data dir and HOME with no inherited GOAT2_*
// variables, then stops the host by closing its stdin. --drop-caches empties the OS file cache before every
// sample (sudo -n: passwordless sudo for purge / drop_caches, or it fails). --official runs the preflight first,
// requires --drop-caches and refuses on a failure. --dry-run boots fake-host.ts instead of a goat2-host build, so the
// whole path can be checked without a build or a packaged app; its numbers are never a baseline. Zero dependencies
// beyond Node.
//
// app (schema v2, Part 14): launches the packaged desktop app with no debugger, reads the hrtime marks it writes in
// bench mode and writes one v2 run per build (app.ts, marks.ts, schema-v2.ts); two builds run interleaved ABAB with
// --runs samples each. --official needs a machine registered as official in machines.json, a clean preflight and
// --drop-caches; anything else is a trend run. gate judges a v2 run against the Part 14 budgets (gate.ts).
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statfsSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { arch, cpus, platform, release, tmpdir, totalmem } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runDiffCli } from "./diff.ts";
import { type AppBuild, FAKE_APP, resolveAppTarget, runApp } from "./app.ts";
import { readTreeFootprint } from "./footprint.ts";
import { formatAbComparison, formatGateMarkdown, gateRun, runGateCli } from "./gate.ts";
import { matchMachine, readMachineRegistry, resolveBenchMode } from "./machines.ts";
import { SCENARIOS } from "./marks.ts";
import { DRY_RUN_SHA_V2 } from "./schema-v2.ts";
import {
  type BenchRun,
  DRY_RUN_SHA,
  HOST_BOOT_METRIC_IDS,
  type MachineProfile,
  type Measurement,
  measurementOf,
  type MetricId,
  parseBenchRun,
  SCHEMA_VERSION,
  sameMachine,
} from "./schema.ts";

export function machineProfile(): MachineProfile {
  const list = cpus();
  return {
    os: platform(),
    osRelease: release(),
    arch: arch(),
    cpuModel: list[0]?.model.trim() || "unknown",
    cpuCount: list.length,
    memoryMb: Math.round(totalmem() / (1024 * 1024)),
  };
}

// ---------- preflight ----------

export interface PreflightLimits {
  readonly minFreeGb: number;
  readonly maxSwapMb: number;
  readonly maxBackgroundCores: number;
}

export interface PreflightReadings {
  readonly freeGb: number;
  /** null when the platform gives no swap figure. */
  readonly swapUsedMb: number | null;
  readonly backgroundCores: number;
  /** Process ids of goat2-host processes still running; null when they could not be listed. */
  readonly leftoverHostPids: readonly number[] | null;
}

export interface PreflightCheck {
  readonly id: "disk" | "swap" | "background-cpu" | "leftover-hosts";
  readonly ok: boolean;
  readonly value: number | null;
  readonly limit: number;
  readonly detail: string;
}

export interface PreflightReport {
  readonly schemaVersion: typeof SCHEMA_VERSION;
  readonly kind: "ademark-preflight";
  readonly ready: boolean;
  readonly checkedAt: string;
  readonly machine: MachineProfile;
  readonly checks: readonly PreflightCheck[];
}

/** Pure: judges readings against limits. A reading that could not be taken fails its check. */
export function evaluatePreflight(readings: PreflightReadings, limits: PreflightLimits): PreflightCheck[] {
  const r2 = (n: number) => Math.round(n * 100) / 100;
  return [
    {
      id: "disk",
      ok: readings.freeGb >= limits.minFreeGb,
      value: r2(readings.freeGb),
      limit: limits.minFreeGb,
      detail: `${r2(readings.freeGb)} GB free, needs >= ${limits.minFreeGb} GB`,
    },
    {
      id: "swap",
      ok: readings.swapUsedMb !== null && readings.swapUsedMb <= limits.maxSwapMb,
      value: readings.swapUsedMb === null ? null : r2(readings.swapUsedMb),
      limit: limits.maxSwapMb,
      detail:
        readings.swapUsedMb === null
          ? "swap use could not be read"
          : `${r2(readings.swapUsedMb)} MB swap in use, needs <= ${limits.maxSwapMb} MB (reboot clears it)`,
    },
    {
      id: "background-cpu",
      ok: readings.backgroundCores < limits.maxBackgroundCores,
      value: Math.round(readings.backgroundCores * 1000) / 1000,
      limit: limits.maxBackgroundCores,
      detail: `${Math.round(readings.backgroundCores * 1000) / 1000} cores busy outside the harness, needs < ${limits.maxBackgroundCores}`,
    },
    {
      id: "leftover-hosts",
      ok: readings.leftoverHostPids !== null && readings.leftoverHostPids.length === 0,
      value: readings.leftoverHostPids === null ? null : readings.leftoverHostPids.length,
      limit: 0,
      detail:
        readings.leftoverHostPids === null
          ? "goat2-host processes could not be listed"
          : readings.leftoverHostPids.length === 0
            ? "no goat2-host running"
            : `goat2-host still running: pid ${readings.leftoverHostPids.join(", ")}`,
    },
  ];
}

/** macOS `sysctl -n vm.swapusage`: "total = 2048.00M  used = 1024.50M  free = ...". */
export function parseMacSwapUsage(text: string): number | null {
  const m = /used\s*=\s*([\d.]+)([KMG])/.exec(text);
  if (m === null) return null;
  const n = Number(m[1]);
  return m[2] === "G" ? n * 1024 : m[2] === "K" ? n / 1024 : n;
}

/** Linux /proc/meminfo: SwapTotal - SwapFree, in MB. */
export function parseLinuxSwapUsage(meminfo: string): number | null {
  const total = /^SwapTotal:\s+(\d+) kB/m.exec(meminfo);
  const free = /^SwapFree:\s+(\d+) kB/m.exec(meminfo);
  if (total === null || free === null) return null;
  return (Number(total[1]) - Number(free[1])) / 1024;
}

function readSwapUsedMb(): number | null {
  if (platform() === "darwin") {
    const out = spawnSync("sysctl", ["-n", "vm.swapusage"], { encoding: "utf8" });
    return out.status === 0 ? parseMacSwapUsage(out.stdout) : null;
  }
  if (platform() === "linux" && existsSync("/proc/meminfo")) return parseLinuxSwapUsage(readFileSync("/proc/meminfo", "utf8"));
  return null;
}

/** Busy cores over the window from the kernel's per-core counters; the harness only sleeps meanwhile. */
async function sampleBusyCores(windowMs: number): Promise<number> {
  const snapshot = () => cpus().map((c) => c.times);
  const a = snapshot();
  await new Promise((done) => setTimeout(done, windowMs));
  const b = snapshot();
  let busy = 0;
  let total = 0;
  b.forEach((t, i) => {
    const s = a[i];
    if (s === undefined) return;
    const idle = t.idle - s.idle;
    const all = t.user - s.user + (t.nice - s.nice) + (t.sys - s.sys) + (t.irq - s.irq) + idle;
    busy += all - idle;
    total += all;
  });
  return total === 0 ? 0 : (busy / total) * b.length;
}

/** goat2-host pids from `ps -A -o pid=,comm=` (executable path only, never arguments): basename match. */
export function parseHostPids(psOutput: string): number[] {
  const pids: number[] = [];
  for (const line of psOutput.split("\n")) {
    const m = /^\s*(\d+)\s+(.+?)\s*$/.exec(line);
    if (m === null) continue;
    if ((m[2] ?? "").split("/").pop() === "goat2-host") pids.push(Number(m[1]));
  }
  return pids;
}

/** goat2-host process ids, by executable name only (never command lines). pgrep -x misses some macOS hosts. */
function listHostPids(): number[] | null {
  if (platform() === "win32") {
    const out = spawnSync("tasklist", ["/FI", "IMAGENAME eq goat2-host.exe", "/FO", "CSV", "/NH"], { encoding: "utf8" });
    if (out.status !== 0) return null;
    return [...out.stdout.matchAll(/^"goat2-host\.exe","(\d+)"/gm)].map((m) => Number(m[1]));
  }
  const out = spawnSync("ps", ["-A", "-o", "pid=,comm="], { encoding: "utf8" });
  if (out.status !== 0) return null;
  return parseHostPids(out.stdout);
}

export async function runPreflight(path: string, limits: PreflightLimits, cpuWindowMs: number): Promise<PreflightReport> {
  const fs = statfsSync(path);
  const readings: PreflightReadings = {
    // Decimal GB, as scripts/disk-preflight.sh counts.
    freeGb: (fs.bavail * fs.bsize) / 1e9,
    swapUsedMb: readSwapUsedMb(),
    backgroundCores: await sampleBusyCores(cpuWindowMs),
    leftoverHostPids: listHostPids(),
  };
  const checks = evaluatePreflight(readings, limits);
  return {
    schemaVersion: SCHEMA_VERSION,
    kind: "ademark-preflight",
    ready: checks.every((c) => c.ok),
    checkedAt: new Date().toISOString(),
    machine: machineProfile(),
    checks,
  };
}

// ---------- host boot ----------

/** Empties the OS file cache so the next boot reads the binary from disk. Throws when sudo needs a password. */
export function dropFileCaches(): void {
  const args =
    platform() === "darwin"
      ? ["-n", "purge"]
      : platform() === "linux"
        ? ["-n", "sh", "-c", "sync && echo 3 > /proc/sys/vm/drop_caches"]
        : null;
  if (args === null) throw new Error(`--drop-caches is not supported on ${platform()}`);
  const out = spawnSync("sudo", args, { encoding: "utf8" });
  if (out.status !== 0) {
    throw new Error(`--drop-caches: sudo ${args.slice(1).join(" ")} failed (${out.stderr.trim() || `exit ${out.status}`}); allow it without a password for the bench user`);
  }
}

export interface BootSample {
  readonly announceMs: number;
  readonly readyMs: number;
  /** RSS of the host and everything under it after --settle-ms (MB); null only when a caller builds a sample by hand. */
  readonly rssMb: number | null;
  /** How many processes ran under the host at that moment; null where it cannot be read. */
  readonly children: number | null;
  /** The host's pid and the pids under it at that moment, so a caller can check none outlived the run. */
  readonly hostPid: number | null;
  readonly descendantPids: readonly number[];
}

/** What host-boot starts: a goat2-host binary, or a launcher plus arguments (--dry-run: node fake-host.ts). */
export interface HostCommand {
  readonly file: string;
  readonly args: readonly string[];
}

/** The stand-in host --dry-run and the tests boot (fake-host.ts, run by this Node). */
export const FAKE_HOST: HostCommand = {
  file: process.execPath,
  args: [fileURLToPath(new URL("./fake-host.ts", import.meta.url))],
};

export { DRY_RUN_SHA };

/** The start line the desktop app waits for (hostSupervisor.ts parseAnnounce): a JSON object with wsUrl and port. */
export function parseStartLine(line: string): { readonly port: number } | null {
  const text = line.trim();
  if (!text.startsWith("{")) return null;
  try {
    const value = JSON.parse(text) as Record<string, unknown>;
    if (typeof value.wsUrl !== "string" || typeof value.port !== "number") return null;
    return { port: value.port };
  } catch {
    return null;
  }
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

/** Kills the host and everything it started (its process group; Windows: the tree). Already gone is fine. */
function killTree(pid: number): void {
  if (platform() === "win32") {
    spawnSync("taskkill", ["/T", "/F", "/PID", String(pid)], { windowsHide: true });
    return;
  }
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    // ESRCH: the group already left.
  }
}

/**
 * One cold boot in a fresh scratch data dir and HOME, started as the desktop app starts it (main.ts: an app-owned
 * host with GOAT2_SHELL_ENV=desktop, so no login-shell probe). Only PATH, the scratch locations and, on Windows, the
 * variables CreateProcess needs reach the host: no GOAT2_*, GOAT_* or ELECTRON_RUN_AS_NODE from this shell.
 */
export async function bootOnce(host: HostCommand, timeoutMs: number, engine: string | null, settleMs = 0): Promise<BootSample> {
  const scratch = mkdtempSync(join(tmpdir(), "goat2-ademark-host-"));
  const dataDir = join(scratch, "data");
  const home = join(scratch, "home");
  mkdirSync(dataDir);
  mkdirSync(home);
  const port = await freePort();
  const env: Record<string, string> = {
    PATH: process.env.PATH ?? "",
    HOME: home,
    TMPDIR: scratch,
    GOAT2_DATA_DIR: dataDir,
    GOAT2_HOST_PORT: String(port),
    GOAT2_HOST_OWNER: "app",
    GOAT2_SHELL_ENV: "desktop",
    ...(engine !== null ? { GOAT2_ENGINE: engine } : {}),
  };
  if (platform() === "win32") {
    env.USERPROFILE = home;
    env.TEMP = scratch;
    env.TMP = scratch;
    for (const name of ["SYSTEMROOT", "COMSPEC", "PATHEXT"]) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
  }
  const started = performance.now();
  const child = spawn(host.file, [...host.args, "--data-dir", dataDir, "--port", String(port)], {
    env,
    stdio: ["pipe", "pipe", "pipe"],
    // Own process group on POSIX, so a stuck host is killed with everything it started.
    detached: platform() !== "win32",
    windowsHide: true,
  });
  // A host that already left makes the stdin close below fail with EPIPE: not an error here.
  child.stdin.on("error", () => {});
  let stderrTail = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk: string) => {
    stderrTail = (stderrTail + chunk).slice(-4000);
  });
  let exited: string | null = null;
  const exitPromise = new Promise<void>((done) => {
    child.once("exit", (code, signal) => {
      exited = `exit ${code ?? signal}`;
      done();
    });
    child.once("error", (error) => {
      exited = error.message;
      done();
    });
  });
  try {
    const announce = await new Promise<{ ms: number; port: number }>((done, fail) => {
      let pending = "";
      const timer = setTimeout(() => fail(new Error(`no start line within ${timeoutMs} ms`)), timeoutMs);
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (chunk: string) => {
        pending += chunk;
        let newline = pending.indexOf("\n");
        while (newline >= 0) {
          const line = parseStartLine(pending.slice(0, newline));
          pending = pending.slice(newline + 1);
          if (line !== null) {
            clearTimeout(timer);
            done({ ms: performance.now() - started, port: line.port });
            return;
          }
          newline = pending.indexOf("\n");
        }
      });
      void exitPromise.then(() => {
        clearTimeout(timer);
        fail(new Error(`goat2-host ended before its start line (${exited ?? "unknown"})`));
      });
    });
    const deadline = started + timeoutMs;
    let readyMs: number | null = null;
    while (readyMs === null) {
      if (exited !== null) throw new Error(`goat2-host ended before /health answered (${exited})`);
      if (performance.now() > deadline) throw new Error(`/health did not answer 200 within ${timeoutMs} ms`);
      try {
        const res = await fetch(`http://127.0.0.1:${announce.port}/health`, { signal: AbortSignal.timeout(1000) });
        await res.arrayBuffer();
        if (res.status === 200) readyMs = performance.now() - started;
      } catch {
        // Not listening yet: poll again.
      }
      if (readyMs === null) await new Promise((done) => setTimeout(done, 5));
    }
    if (settleMs > 0) await new Promise((done) => setTimeout(done, settleMs));
    if (exited !== null) throw new Error(`goat2-host ended before its footprint was read (${exited})`);
    const footprint = child.pid !== undefined ? readTreeFootprint(child.pid) : null;
    // The table is read synchronously, so an exit during it is only seen now: let pending exit events land, then
    // check again.
    await new Promise((done) => setImmediate(done));
    if (exited !== null) throw new Error(`goat2-host ended while its footprint was read (${exited})`);
    if (footprint === null) {
      throw new Error("could not read the goat2-host process tree (the host left or exited, or the process table read failed)");
    }
    return {
      announceMs: announce.ms,
      readyMs,
      rssMb: footprint?.rssMb ?? null,
      children: footprint === null ? null : footprint.descendantPids.length,
      hostPid: child.pid ?? null,
      descendantPids: footprint?.descendantPids ?? [],
    };
  } catch (error) {
    const tail = stderrTail.trim().split("\n").slice(-10).join("\n");
    throw new Error(`${error instanceof Error ? error.message : String(error)}${tail ? `\ngoat2-host stderr (last lines):\n${tail}` : ""}`);
  } finally {
    // The app's way to stop a host it owns: close stdin. Kill only if it does not leave in 15 s.
    child.stdin.end();
    const left = await Promise.race([exitPromise.then(() => true), new Promise<boolean>((done) => setTimeout(() => done(false), 15_000))]);
    if (child.pid !== undefined) killTree(child.pid);
    if (!left) {
      await exitPromise;
      process.stderr.write("ademark: goat2-host ignored stdin close for 15 s and was killed with its process group\n");
    }
    rmSync(scratch, { recursive: true, force: true });
  }
}

export function bootRun(sha: string, official: boolean, samples: readonly BootSample[], machine: MachineProfile): BenchRun {
  const metrics: Partial<Record<MetricId, Measurement>> = {
    H1_host_announce_ms: measurementOf(samples.map((s) => Math.round(s.announceMs * 10) / 10)),
    H2_host_ready_ms: measurementOf(samples.map((s) => Math.round(s.readyMs * 10) / 10)),
  };
  // A footprint is recorded only when every sample has one: a median of some samples would misstate the run.
  const rss = samples.map((s) => s.rssMb);
  if (rss.every((v): v is number => typeof v === "number")) metrics.H3_host_rss_mb = measurementOf(rss);
  const children = samples.map((s) => s.children);
  if (children.every((v): v is number => typeof v === "number")) metrics.H4_host_children = measurementOf(children);
  return parseBenchRun({
    schemaVersion: SCHEMA_VERSION,
    sha,
    capturedAt: new Date().toISOString(),
    official,
    machine,
    metrics,
  });
}

/**
 * Adds the new metrics to an existing run of the same commit and machine. The host-boot metrics (H1 to H4) are
 * replaced as one set, so a footprint the new run could not read never survives from an older capture; the A, B
 * and GPU metrics of the file stay.
 */
export function mergeRuns(existing: BenchRun, next: BenchRun): BenchRun {
  if (existing.sha !== next.sha) throw new Error(`--merge: the file measures ${existing.sha}, this run ${next.sha}`);
  if (!sameMachine(existing.machine, next.machine)) throw new Error("--merge: the file was captured on another machine");
  const kept = Object.entries(existing.metrics).filter(([id]) => !HOST_BOOT_METRIC_IDS.includes(id as MetricId));
  const metrics: Partial<Record<MetricId, Measurement>> = { ...Object.fromEntries(kept), ...next.metrics };
  return parseBenchRun({ ...next, official: existing.official && next.official, metrics });
}

// ---------- CLI ----------

interface Flags {
  readonly values: Map<string, string>;
  readonly switches: Set<string>;
}

function parseFlags(argv: readonly string[], valued: readonly string[], switches: readonly string[]): Flags {
  const values = new Map<string, string>();
  const on = new Set<string>();
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i] ?? "";
    if (switches.includes(flag)) {
      on.add(flag);
      continue;
    }
    if (!valued.includes(flag)) throw new Error(`unknown option ${flag}`);
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    values.set(flag, value);
    i += 1;
  }
  return { values, switches: on };
}

function positive(flags: Flags, flag: string, fallback: number, allowZero = false): number {
  const raw = flags.values.get(flag);
  if (raw === undefined) return fallback;
  const n = Number(raw);
  if (!Number.isFinite(n) || n < 0 || (!allowZero && n === 0)) throw new Error(`${flag} must be a positive number`);
  return n;
}

const PREFLIGHT_FLAGS = ["--path", "--min-free-gb", "--max-swap-mb", "--max-background-cores", "--cpu-window-ms"];

function limitsFrom(flags: Flags): PreflightLimits {
  return {
    minFreeGb: positive(flags, "--min-free-gb", 40, true),
    maxSwapMb: positive(flags, "--max-swap-mb", 0, true),
    maxBackgroundCores: positive(flags, "--max-background-cores", 0.1),
  };
}

function printPreflight(report: PreflightReport): void {
  for (const c of report.checks) process.stderr.write(`preflight ${c.ok ? "ok  " : "FAIL"} ${c.id}: ${c.detail}\n`);
  process.stderr.write(`preflight: ${report.ready ? "ready" : "NOT ready"}\n`);
}

async function main(argv: readonly string[]): Promise<number> {
  const modeAt = argv.indexOf("--mode");
  const mode = modeAt >= 0 ? argv[modeAt + 1] : undefined;
  const rest = modeAt >= 0 ? [...argv.slice(0, modeAt), ...argv.slice(modeAt + 2)] : [...argv];
  if (mode === "diff") return runDiffCli(rest, (t) => process.stdout.write(t), (t) => process.stderr.write(t));
  if (mode === "gate") return runGateCli(rest, (t) => process.stdout.write(t), (t) => process.stderr.write(t));
  if (mode === "app") return await appMode(rest);
  if (mode === "preflight") {
    const flags = parseFlags(rest, [...PREFLIGHT_FLAGS, "--json"], []);
    const report = await runPreflight(
      resolve(flags.values.get("--path") ?? "."),
      limitsFrom(flags),
      positive(flags, "--cpu-window-ms", 5000),
    );
    printPreflight(report);
    const json = `${JSON.stringify(report, null, 2)}\n`;
    const out = flags.values.get("--json");
    if (out !== undefined) writeFileSync(out, json);
    else process.stdout.write(json);
    return report.ready ? 0 : 1;
  }
  if (mode === "host-boot") {
    const flags = parseFlags(
      rest,
      [...PREFLIGHT_FLAGS, "--host-binary", "--sha", "--runs", "--timeout-ms", "--settle-ms", "--engine", "--out"],
      ["--official", "--merge", "--drop-caches", "--dry-run"],
    );
    const dryRun = flags.switches.has("--dry-run");
    const hostBinary = flags.values.get("--host-binary");
    if (dryRun) {
      // A dry run checks the harness; its numbers describe fake-host.ts, so nothing may mistake them for a baseline.
      for (const flag of ["--host-binary", "--sha", "--engine"]) {
        if (flags.values.has(flag)) throw new Error(`--dry-run boots fake-host.ts and takes no ${flag}`);
      }
      for (const flag of ["--official", "--merge", "--drop-caches"]) {
        if (flags.switches.has(flag)) throw new Error(`--dry-run cannot be combined with ${flag}: its numbers are not a baseline`);
      }
    }
    const sha = dryRun ? DRY_RUN_SHA : flags.values.get("--sha");
    if (!dryRun && (hostBinary === undefined || sha === undefined)) throw new Error("host-boot needs --host-binary and --sha (or --dry-run)");
    const host: HostCommand = dryRun ? FAKE_HOST : { file: resolve(hostBinary as string), args: [] };
    const official = flags.switches.has("--official");
    // Official runs default to the fake engine so a Codex install (or its absence) stays out of the numbers.
    const engine = flags.values.get("--engine") ?? (official ? "fake" : null);
    if (engine !== null && engine !== "fake" && engine !== "codex") throw new Error("--engine must be fake or codex");
    const runs = positive(flags, "--runs", dryRun ? 3 : 5);
    if (!Number.isInteger(runs)) throw new Error("--runs must be a whole number");
    const dropCaches = flags.switches.has("--drop-caches");
    if (official) {
      if (!dropCaches) throw new Error("--official needs --drop-caches: every official sample starts with a cold file cache");
      const report = await runPreflight(resolve(flags.values.get("--path") ?? "."), limitsFrom(flags), positive(flags, "--cpu-window-ms", 5000));
      printPreflight(report);
      if (!report.ready) {
        process.stderr.write("host-boot: --official refused, the machine is not clean (see preflight above)\n");
        return 1;
      }
    }
    const timeoutMs = positive(flags, "--timeout-ms", 60_000);
    const settleMs = positive(flags, "--settle-ms", dryRun ? 0 : 1000, true);
    if (dryRun) process.stderr.write("host-boot: dry run with fake-host.ts, the numbers check the harness and are not a baseline\n");
    const samples: BootSample[] = [];
    for (let i = 0; i < runs; i += 1) {
      if (dropCaches) dropFileCaches();
      const sample = await bootOnce(host, timeoutMs, engine, settleMs);
      samples.push(sample);
      const footprint = sample.rssMb === null ? "footprint not readable here" : `${sample.rssMb} MB RSS, ${sample.children} under the host`;
      process.stderr.write(`host-boot ${i + 1}/${runs}: start line ${sample.announceMs.toFixed(1)} ms, /health ${sample.readyMs.toFixed(1)} ms, ${footprint}\n`);
    }
    let run = bootRun(sha as string, official, samples, machineProfile());
    const out = flags.values.get("--out");
    if (flags.switches.has("--merge")) {
      if (out === undefined || !existsSync(out)) throw new Error("--merge needs an existing --out file");
      run = mergeRuns(parseBenchRun(JSON.parse(readFileSync(out, "utf8"))), run);
    }
    const json = `${JSON.stringify(run, null, 2)}\n`;
    if (out !== undefined) writeFileSync(out, json);
    else process.stdout.write(json);
    return 0;
  }
  throw new Error("--mode must be preflight, host-boot, diff, app or gate");
}

const SHA_FLAG_RE = /^[0-9a-f]{40}$/u;

async function appMode(rest: readonly string[]): Promise<number> {
  const flags = parseFlags(
    rest,
    [
      ...PREFLIGHT_FLAGS, "--app", "--app-b", "--sha", "--sha-b", "--scenario", "--runs", "--idle-ms", "--sample-ms",
      "--soak-minutes", "--engine", "--seed-data-dir", "--timeout-ms", "--machine", "--out", "--out-b",
    ],
    ["--official", "--drop-caches", "--dry-run", "--ab", "--gate"],
  );
  const dryRun = flags.switches.has("--dry-run");
  const official = flags.switches.has("--official");
  if (dryRun) {
    for (const flag of ["--app", "--app-b", "--sha", "--sha-b", "--engine", "--seed-data-dir"]) {
      if (flags.values.has(flag)) throw new Error("--dry-run runs fake-app.ts and takes no " + flag);
    }
    for (const flag of ["--official", "--drop-caches"]) {
      if (flags.switches.has(flag)) throw new Error("--dry-run cannot be combined with " + flag + ": its numbers are not a baseline");
    }
  } else if (flags.switches.has("--ab")) {
    throw new Error("--ab is the dry-run spelling of an ABAB capture; real builds pass --app-b and --sha-b");
  }
  const scenario = flags.values.get("--scenario") ?? "first-word";
  if (!SCENARIOS.includes(scenario)) throw new Error("--scenario must be one of " + SCENARIOS.join(", "));
  const builds: AppBuild[] = [];
  const two = dryRun ? flags.switches.has("--ab") : flags.values.has("--app-b");
  if (dryRun) {
    builds.push({ label: two ? "A" : null, target: FAKE_APP, sha: DRY_RUN_SHA_V2 });
    if (two) builds.push({ label: "B", target: FAKE_APP, sha: DRY_RUN_SHA_V2 });
  } else {
    const app = flags.values.get("--app");
    const sha = flags.values.get("--sha");
    if (app === undefined || sha === undefined || !SHA_FLAG_RE.test(sha)) throw new Error("app mode needs --app and --sha <40 hex> (or --dry-run)");
    builds.push({ label: two ? "A" : null, target: resolveAppTarget(app), sha });
    if (two) {
      const appB = flags.values.get("--app-b") as string;
      const shaB = flags.values.get("--sha-b");
      if (shaB === undefined || !SHA_FLAG_RE.test(shaB)) throw new Error("--app-b needs --sha-b <40 hex>");
      builds.push({ label: "B", target: resolveAppTarget(appB), sha: shaB });
    }
  }
  if (two && (flags.values.get("--out") === undefined || flags.values.get("--out-b") === undefined)) {
    throw new Error("an ABAB capture writes two runs: pass --out and --out-b");
  }
  const runs = positive(flags, "--runs", dryRun ? 2 : 7);
  if (!Number.isInteger(runs)) throw new Error("--runs must be a whole number");
  const idleMs = positive(flags, "--idle-ms", dryRun ? 100 : 60_000);
  if (official && idleMs !== 60_000) throw new Error("--official measures A5b and A6 over the Part 14 60 s idle window: drop --idle-ms");
  const soak = scenario === "soak";
  const sampleMs = soak ? positive(flags, "--sample-ms", dryRun ? 20 : 60_000) : null;
  const soakMs = soak ? positive(flags, "--soak-minutes", dryRun ? 0.005 : 60) * 60_000 : null;
  const engine = flags.values.get("--engine") ?? (dryRun ? null : "fake");
  if (engine !== null && engine !== "fake" && engine !== "codex") throw new Error("--engine must be fake or codex");
  const timeoutMs = positive(flags, "--timeout-ms", (soakMs ?? idleMs) + 120_000);
  const seed = flags.values.get("--seed-data-dir");
  const machine = machineProfile();
  const registered = matchMachine(readMachineRegistry(), machine);
  const asked = flags.values.get("--machine");
  if (asked !== undefined && registered?.id !== asked) {
    throw new Error("--machine " + asked + ": this machine matches " + (registered === null ? "no registered machine" : registered.id));
  }
  const benchMode = resolveBenchMode(registered, official);
  const dropCaches = flags.switches.has("--drop-caches");
  if (official) {
    if (!dropCaches) throw new Error("--official needs --drop-caches: every official cold launch starts with a cold file cache");
    const report = await runPreflight(resolve(flags.values.get("--path") ?? "."), limitsFrom(flags), positive(flags, "--cpu-window-ms", 5000));
    printPreflight(report);
    if (!report.ready) {
      process.stderr.write("app: --official refused, the machine is not clean (see preflight above)\n");
      return 1;
    }
  }
  if (dryRun) process.stderr.write("app: dry run with fake-app.ts, the numbers check the harness and are not a baseline\n");
  const results = await runApp({
    builds, runs, scenario, idleMs, sampleMs, soakMs, engine, timeoutMs, seedDataDir: seed === undefined ? null : resolve(seed),
    mode: benchMode, machineId: registered?.id ?? null, machine,
    ...(dropCaches ? { beforeCold: dropFileCaches } : {}),
    log: (line) => process.stderr.write(line + "\n"),
  });
  const outs = [flags.values.get("--out"), flags.values.get("--out-b")];
  results.forEach((run, i) => {
    const json = JSON.stringify(run, null, 2) + "\n";
    const out = outs[i];
    if (out !== undefined) writeFileSync(out, json);
    else process.stdout.write(json);
  });
  if (!flags.switches.has("--gate")) return 0;
  const reports = results.map(gateRun);
  if (results.length === 2) process.stderr.write(formatAbComparison(results[0] as never, results[1] as never) + "\n");
  for (const report of reports) process.stderr.write(formatGateMarkdown(report) + "\n");
  return reports.every((r) => r.pass) ? 0 : 1;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (error: unknown) => {
      process.stderr.write(`ademark: ${error instanceof Error ? error.message : String(error)}\n`);
      process.exitCode = 2;
    },
  );
}
