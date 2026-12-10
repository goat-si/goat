#!/usr/bin/env node
// Local performance benchmark for the macOS computer use helper "GOAT 2 Computer Use (Dev).app"
// (docs/operations/computer-use-dev.md). Every measurement goes through the signed helper app, the process macOS
// privacy settings know; it never starts a raw cua-driver, which would add a privacy entry of its own.
//
//   node scripts/bench-cua-dev.ts                               build the Dev helper (pinned driver), benchmark it
//   node scripts/bench-cua-dev.ts --cua-driver ~/src/cua/target/release/cua-driver --out after.json
//   node scripts/bench-cua-dev.ts --helper "<path>/GOAT 2 Computer Use (Dev).app" --compare before.json
//   node scripts/bench-cua-dev.ts --dry-run                     print the plan; builds and starts nothing
//
// Options:
//   --helper <path.app>          benchmark this Dev helper instead of building one
//   --cua-driver <path>          build the helper around a locally built cua-driver (build-computer-use-helper.sh)
//   --sign-identity <id> | --ad-hoc   signing for that build (default: the keychain's own certificate)
//   --arch arm64|x86_64|universal     arch for that build
//   --iterations <n>             measured calls per metric (default 20); --warmup <n> unmeasured first (default 2)
//   --target-bundle-id <id>      app whose window the AX snapshot reads (default com.apple.finder)
//   --timeout-ms <n>             deadline for each call (default 30000)
//   --skip-mcp                   only the service-mode metrics (no driver session)
//   --out <file.json>            write the report; --compare <before.json> prints a before/after table
//   --json                       print the report JSON instead of the table
//
// Service mode: the helper's own executable with no arguments prints a JSON greeting, then answers newline JSON
// requests {id, method, params} (apps/desktop/native/computer-use-helper/main.swift). MCP mode (--mcp
// --capability-manifest <file>) relays MCP JSON-RPC to the bundled driver (McpRelay.swift); metrics that need a
// grant this helper lacks are reported as skipped, not failed. Memory is read with ps (pid, rss and command name
// only) over the helper's process tree: launcher, service and driver.
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

export const DEV_HELPER_BUNDLE_ID = "si.goat.goat2.dev.computer-use";
export const REPORT_SCHEMA = "goat2.cua-bench/1";
export const BENCH_TOOLS = ["check_permissions", "list_apps", "list_windows", "get_window_state"] as const;
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const BUILD_SCRIPT = path.join(REPO, "scripts", "build-computer-use-helper.sh");
const MCP_PROTOCOL_VERSION = "2025-06-18";

export interface BenchOptions {
  helper?: string;
  cuaDriver?: string;
  signIdentity?: string;
  adHoc: boolean;
  arch?: string;
  iterations: number;
  warmup: number;
  targetBundleId: string;
  timeoutMs: number;
  skipMcp: boolean;
  out?: string;
  compare?: string;
  json: boolean;
  dryRun: boolean;
  help: boolean;
}

export interface MetricSummary {
  unit: "ms" | "kB";
  n: number;
  min: number | null;
  p50: number | null;
  p95: number | null;
  max: number | null;
  mean: number | null;
  errors: number;
  skipped?: string;
}

export interface Signing {
  mode: "team" | "ad-hoc";
  team: string | null;
  designatedRequirement: string | null;
}

export interface BenchReport {
  schema: typeof REPORT_SCHEMA;
  startedAt: string;
  host: { platform: string; release: string; arch: string; cpuModel: string };
  helper: { path: string; bundleId: string; version: string | null; cdhash: string | null; signing: Signing };
  driver: { version: string | null };
  config: { iterations: number; warmup: number; targetBundleId: string };
  grants: { accessibility: boolean | null; screenRecording: boolean | null };
  metrics: Record<string, MetricSummary>;
}

export interface BenchPlan {
  helper: string | null;
  build: string[] | null;
  checks: string[];
  metrics: string[];
  config: BenchReport["config"];
}

export interface RssSample {
  totalKb: number;
  driverKb: number | null;
}

/** Everything the runner does to the machine, so tests can run it against a fake helper on any OS. */
export interface BenchDeps {
  now(): number;
  spawn(executable: string, args: string[]): cp.ChildProcessWithoutNullStreams;
  bundleField(app: string, key: string): string | null;
  signature(app: string): { cdhash: string | null; signing: Signing };
  driverVersion(app: string): string | null;
  sampleRss(pid: number): RssSample;
  warn(line: string): void;
}

export class UsageError extends Error {}

const VALUE_FLAGS: Record<string, keyof BenchOptions> = {
  "--helper": "helper",
  "--cua-driver": "cuaDriver",
  "--sign-identity": "signIdentity",
  "--arch": "arch",
  "--iterations": "iterations",
  "--warmup": "warmup",
  "--target-bundle-id": "targetBundleId",
  "--timeout-ms": "timeoutMs",
  "--out": "out",
  "--compare": "compare",
};
const BOOL_FLAGS: Record<string, keyof BenchOptions> = {
  "--ad-hoc": "adHoc",
  "--skip-mcp": "skipMcp",
  "--json": "json",
  "--dry-run": "dryRun",
  "--help": "help",
  "-h": "help",
};

function wholeNumber(text: string, flag: string, min: number): number {
  const value = Number(text);
  if (!Number.isInteger(value) || value < min) throw new UsageError(flag + " needs a whole number >= " + min);
  return value;
}

export function parseArgs(argv: readonly string[]): BenchOptions {
  const options: BenchOptions = {
    adHoc: false,
    iterations: 20,
    warmup: 2,
    targetBundleId: "com.apple.finder",
    timeoutMs: 30_000,
    skipMcp: false,
    json: false,
    dryRun: false,
    help: false,
  };
  const record = options as unknown as Record<string, unknown>;
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i] ?? "";
    const boolKey = BOOL_FLAGS[flag];
    const valueKey = VALUE_FLAGS[flag];
    if (boolKey !== undefined) {
      record[boolKey] = true;
    } else if (valueKey !== undefined) {
      const value = argv[i + 1];
      if (value === undefined || value === "") throw new UsageError(flag + " needs a value");
      i += 1;
      if (valueKey === "iterations") options.iterations = wholeNumber(value, flag, 1);
      else if (valueKey === "warmup") options.warmup = wholeNumber(value, flag, 0);
      else if (valueKey === "timeoutMs") options.timeoutMs = wholeNumber(value, flag, 100);
      else record[valueKey] = value;
    } else {
      throw new UsageError("unknown argument " + flag);
    }
  }
  if (options.adHoc && options.signIdentity !== undefined) {
    throw new UsageError("--ad-hoc and --sign-identity cannot be combined");
  }
  const buildFlags = [options.cuaDriver, options.signIdentity, options.arch].some((v) => v !== undefined);
  if (options.helper !== undefined && (buildFlags || options.adHoc)) {
    throw new UsageError("--helper benchmarks an existing app; the build options do not apply to it");
  }
  if (options.arch !== undefined && !["arm64", "x86_64", "universal"].includes(options.arch)) {
    throw new UsageError("--arch needs arm64, x86_64 or universal");
  }
  return options;
}

/** The scripts/build-computer-use-helper.sh argv for a Dev helper with these options. */
export function buildCommand(options: BenchOptions): string[] {
  const argv = [BUILD_SCRIPT, "--channel", "dev"];
  if (options.arch !== undefined) argv.push("--arch", options.arch);
  if (options.cuaDriver !== undefined) argv.push("--cua-driver", path.resolve(options.cuaDriver));
  if (options.signIdentity !== undefined) argv.push("--sign-identity", options.signIdentity);
  if (options.adHoc) argv.push("--ad-hoc");
  return argv;
}

export function metricNames(skipMcp: boolean): string[] {
  const service = ["service.cold_start_ms", "service.permissions_rtt_ms", "service.list_apps_ms", "rss.service_kb"];
  if (skipMcp) return service;
  return [
    ...service,
    "mcp.cold_start_ms",
    "mcp.check_permissions_ms",
    "mcp.list_windows_ms",
    "mcp.window_state_ms",
    "rss.mcp_tree_kb",
    "rss.driver_kb",
  ];
}

export function plan(options: BenchOptions): BenchPlan {
  return {
    helper: options.helper === undefined ? null : path.resolve(options.helper),
    build: options.helper === undefined ? buildCommand(options) : null,
    checks: ["bundle id " + DEV_HELPER_BUNDLE_ID, "codesign --verify --strict --deep", "designated requirement"],
    metrics: metricNames(options.skipMcp),
    config: { iterations: options.iterations, warmup: options.warmup, targetBundleId: options.targetBundleId },
  };
}

/** The capability manifest NativeManifest.swift accepts (crates/goat2-host-cua/src/cua/manifest.rs). */
export function capabilityManifest(apps: readonly string[], allowed: readonly string[] = BENCH_TOOLS): string {
  const lines = ["# Written by GOAT at each driver start. See ADR-0022.", "version: 3", "resources:", "  desktop:"];
  lines.push("    display: true");
  if (apps.length === 0) lines.push("  apps: []");
  else lines.push("  apps:", ...apps.map((id) => "    - bundle_id: " + JSON.stringify(id)));
  lines.push("allow:", "  tools:", ...allowed.map((tool) => "    - " + JSON.stringify(tool)), "");
  return lines.join("\n");
}

const round = (value: number): number => Math.round(value * 100) / 100;

/** Nearest-rank percentiles over the measured values. */
export function summarize(
  values: readonly number[],
  unit: MetricSummary["unit"],
  errors = 0,
  skipped?: string,
): MetricSummary {
  const sorted = [...values].sort((a, b) => a - b);
  const rank = (p: number): number | null => {
    if (sorted.length === 0) return null;
    return round(sorted[Math.max(0, Math.ceil(p * sorted.length) - 1)] ?? 0);
  };
  const summary: MetricSummary = {
    unit,
    n: sorted.length,
    min: sorted.length ? round(sorted[0] ?? 0) : null,
    p50: rank(0.5),
    p95: rank(0.95),
    max: sorted.length ? round(sorted[sorted.length - 1] ?? 0) : null,
    mean: sorted.length ? round(sorted.reduce((a, b) => a + b, 0) / sorted.length) : null,
    errors,
  };
  if (skipped !== undefined) summary.skipped = skipped;
  return summary;
}

const cell = (value: number | null | undefined): string => String(value ?? "-");

export function formatTable(report: BenchReport): string {
  const rows = ["| metric | n | p50 | p95 | min | max | note |", "|---|---:|---:|---:|---:|---:|---|"];
  for (const [name, m] of Object.entries(report.metrics)) {
    const note = m.skipped ?? (m.errors > 0 ? m.errors + " errors" : "");
    rows.push("| " + [name, m.n, cell(m.p50), cell(m.p95), cell(m.min), cell(m.max), note].join(" | ") + " |");
  }
  return rows.join("\n");
}

function percentChange(before: number | null | undefined, after: number | null | undefined): string {
  if (before === null || before === undefined || after === null || after === undefined || before === 0) return "-";
  const pct = ((after - before) * 100) / before;
  return (pct > 0 ? "+" : "") + pct.toFixed(1) + "%";
}

export function formatCompare(before: BenchReport, after: BenchReport): string {
  if (before.schema !== REPORT_SCHEMA || after.schema !== REPORT_SCHEMA) {
    throw new UsageError("report schema mismatch: expected " + REPORT_SCHEMA);
  }
  const rows = [
    "| metric | before p50 | after p50 | p50 change | before p95 | after p95 | p95 change |",
    "|---|---:|---:|---:|---:|---:|---:|",
  ];
  for (const [name, b] of Object.entries(after.metrics)) {
    const a = before.metrics[name];
    const p50 = [cell(a?.p50), cell(b.p50), percentChange(a?.p50, b.p50)];
    const p95 = [cell(a?.p95), cell(b.p95), percentChange(a?.p95, b.p95)];
    rows.push("| " + [name, ...p50, ...p95].join(" | ") + " |");
  }
  return rows.join("\n");
}

/** A string value of an XML Info.plist (the reader off macOS and in tests). */
export function plistString(xml: string, key: string): string | null {
  const escaped = key.replace(/[.*+?^$(){}|[\]\\]/g, "\\$&");
  const match = new RegExp("<key>\\s*" + escaped + "\\s*</key>\\s*<string>([^<]*)</string>").exec(xml);
  if (match === null) return null;
  const decoded = (match[1] ?? "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"');
  return decoded.replace(/&apos;/g, "'").replace(/&amp;/g, "&").trim() || null;
}

/** Refuses anything but a Dev helper app bundle, before anything is started. */
export function checkHelperApp(app: string, bundleField: BenchDeps["bundleField"]): string {
  const resolved = path.resolve(app);
  if (path.basename(resolved) === "cua-driver") {
    throw new UsageError("the benchmark runs the signed helper app, never a raw cua-driver: " + resolved);
  }
  if (!resolved.endsWith(".app") || !fs.statSync(resolved, { throwIfNoEntry: false })?.isDirectory()) {
    throw new UsageError("--helper needs an existing .app directory: " + resolved);
  }
  const id = bundleField(resolved, "CFBundleIdentifier");
  if (id !== DEV_HELPER_BUNDLE_ID) {
    throw new UsageError("only the Dev helper (" + DEV_HELPER_BUNDLE_ID + ") is benchmarked, not " + (id ?? "?"));
  }
  return resolved;
}

type Message = Record<string, unknown>;

/** Reads newline-delimited JSON objects from a stream and hands each to the first waiter that wants it. */
class JsonLines {
  private buffer = "";
  private readonly queue: Message[] = [];
  private waiters: { want: (m: Message) => boolean; done: (m: Message) => void; fail: (e: Error) => void }[] = [];
  private ended = false;

  constructor(stream: NodeJS.ReadableStream) {
    stream.setEncoding("utf8");
    stream.on("data", (chunk: string) => this.push(chunk));
    stream.on("end", () => this.fail(new Error("the helper closed its output")));
  }

  /** Ends the stream for every waiter, now and later (the process ended or could not start). */
  fail(error: Error): void {
    this.ended = true;
    for (const waiter of this.waiters.splice(0)) waiter.fail(error);
  }

  private push(chunk: string): void {
    this.buffer += chunk;
    let newline = this.buffer.indexOf("\n");
    while (newline >= 0) {
      const line = this.buffer.slice(0, newline).trim();
      this.buffer = this.buffer.slice(newline + 1);
      newline = this.buffer.indexOf("\n");
      if (!line.startsWith("{")) continue;
      try {
        this.deliver(JSON.parse(line) as Message);
      } catch {
        // The helper writes only JSON objects on these streams; a line that does not parse is skipped.
      }
    }
  }

  private deliver(message: Message): void {
    const index = this.waiters.findIndex((w) => w.want(message));
    if (index < 0) {
      this.queue.push(message);
      return;
    }
    this.waiters.splice(index, 1)[0]?.done(message);
  }

  next(want: (m: Message) => boolean, timeoutMs: number, what: string): Promise<Message> {
    const queued = this.queue.findIndex(want);
    if (queued >= 0) return Promise.resolve(this.queue.splice(queued, 1)[0] as Message);
    if (this.ended) return Promise.reject(new Error(what + ": the helper closed its output"));
    return new Promise<Message>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiters = this.waiters.filter((w) => w !== waiter);
        reject(new Error(what + ": no answer within " + timeoutMs + " ms"));
      }, timeoutMs);
      const waiter = {
        want,
        done: (m: Message) => {
          clearTimeout(timer);
          resolve(m);
        },
        fail: (e: Error) => {
          clearTimeout(timer);
          reject(new Error(what + ": " + e.message));
        },
      };
      this.waiters.push(waiter);
    });
  }
}

interface Launch {
  child: cp.ChildProcessWithoutNullStreams;
  out: JsonLines;
  /** Settles once the process is gone: closed after running, or failed to start. */
  gone: Promise<void>;
}

/** Starts one helper process with every failure routed to its readers instead of an unhandled event. */
function launch(deps: BenchDeps, executable: string, args: string[]): Launch {
  const child = deps.spawn(executable, args);
  const out = new JsonLines(child.stdout);
  const gone = new Promise<void>((resolve) => {
    child.once("close", () => resolve());
    child.once("error", (error) => {
      out.fail(new Error("could not run the helper: " + error.message));
      resolve();
    });
  });
  // A write after the helper ended fails with EPIPE; the waiting reader already reports that.
  child.stdin.on("error", () => undefined);
  child.stderr.resume();
  return { child, out, gone };
}

/** A bound for a wait; unref'd so a bound that lost its race never holds the process open. */
const delay = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms).unref());

/** Ends a helper launch: stdin closed (its signal to quit), SIGKILL past the grace, bounded wait for the end. */
async function stop(run: Launch, graceMs = 5_000): Promise<void> {
  const { child } = run;
  if (child.pid !== undefined && child.exitCode === null && child.signalCode === null) {
    child.stdin.end();
    const timer = setTimeout(() => child.kill("SIGKILL"), graceMs);
    await Promise.race([run.gone, delay(graceMs * 2)]);
    clearTimeout(timer);
  }
  await Promise.race([run.gone, delay(graceMs)]);
}

interface Samples {
  values: number[];
  errors: number;
  skipped?: string;
}

type CallOutcome = { ok: true } | { ok: false; reason: string };

/** Warmup plus measured calls; the first refused call (usually a missing grant) marks the metric skipped. */
async function measure(deps: BenchDeps, options: BenchOptions, call: () => Promise<CallOutcome>): Promise<Samples> {
  const samples: Samples = { values: [], errors: 0 };
  for (let i = 0; i < options.warmup + options.iterations; i += 1) {
    const start = deps.now();
    const outcome = await call();
    const elapsed = deps.now() - start;
    if (!outcome.ok) {
      samples.errors += 1;
      samples.skipped = outcome.reason;
      break;
    }
    if (i >= options.warmup) samples.values.push(elapsed);
  }
  return samples;
}

function asRecord(value: unknown): Message | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Message) : null;
}

/** Why an MCP reply failed (JSON-RPC error or isError result), or null when it succeeded. */
export function toolFailure(reply: Message): string | null {
  const error = asRecord(reply.error);
  if (error !== null) return String(error.message ?? "JSON-RPC error").slice(0, 160);
  const result = asRecord(reply.result);
  if (result?.isError === true) {
    const first = Array.isArray(result.content) ? asRecord(result.content[0]) : null;
    return String(first?.text ?? "the tool reported an error").slice(0, 160);
  }
  return null;
}

function structuredList(reply: Message, key: string): Message[] {
  const list = asRecord(asRecord(reply.result)?.structuredContent)?.[key];
  return Array.isArray(list) ? list.map(asRecord).filter((v): v is Message => v !== null) : [];
}

function record(report: BenchReport, metric: string, samples: Samples): void {
  report.metrics[metric] = summarize(samples.values, "ms", samples.errors, samples.skipped);
}

async function serviceMetrics(deps: BenchDeps, options: BenchOptions, executable: string, report: BenchReport) {
  const started = deps.now();
  const run = launch(deps, executable, []);
  const { child, out } = run;
  try {
    await out.next((m) => m.type === "hello", options.timeoutMs, "service greeting");
    report.metrics["service.cold_start_ms"] = summarize([deps.now() - started], "ms");
    let sequence = 0;
    const request = (method: string): Promise<Message> => {
      sequence += 1;
      const id = "bench-" + sequence;
      child.stdin.write(JSON.stringify({ id, method, params: {} }) + "\n");
      return out.next((m) => m.id === id, options.timeoutMs, method);
    };
    const grants = asRecord((await request("permissions")).result);
    report.grants = {
      accessibility: typeof grants?.accessibility === "boolean" ? grants.accessibility : null,
      screenRecording: typeof grants?.screenRecording === "boolean" ? grants.screenRecording : null,
    };
    const methods = [
      ["service.permissions_rtt_ms", "permissions"],
      ["service.list_apps_ms", "listApps"],
    ] as const;
    for (const [metric, method] of methods) {
      const samples = await measure(deps, options, async () => {
        const error = asRecord((await request(method)).error);
        return error === null ? { ok: true } : { ok: false, reason: String(error.message ?? error.code ?? method) };
      });
      record(report, metric, samples);
    }
    report.metrics["rss.service_kb"] = summarize([deps.sampleRss(child.pid ?? 0).totalKb], "kB");
  } finally {
    await stop(run);
  }
}

async function mcpMetrics(deps: BenchDeps, options: BenchOptions, executable: string, report: BenchReport) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "goat2-cua-bench-"));
  let run: Launch | undefined;
  try {
    const manifestPath = path.join(dir, "capability-manifest.yaml");
    fs.writeFileSync(manifestPath, capabilityManifest([options.targetBundleId]), { mode: 0o600 });
    const started = deps.now();
    run = launch(deps, executable, ["--mcp", "--capability-manifest", manifestPath]);
    const { child, out } = run;
    let sequence = 0;
    const rpc = (method: string, params: Message): Promise<Message> => {
      sequence += 1;
      const id = sequence;
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
      return out.next((m) => m.id === id, options.timeoutMs, method);
    };
    const callTool = (name: string, args: Message) => rpc("tools/call", { name, arguments: args });
    const init = await rpc("initialize", {
      protocolVersion: MCP_PROTOCOL_VERSION,
      capabilities: {},
      clientInfo: { name: "goat2-cua-bench", version: "1" },
    });
    const initFailure = toolFailure(init);
    if (initFailure !== null) throw new Error("MCP initialize failed: " + initFailure);
    report.metrics["mcp.cold_start_ms"] = summarize([deps.now() - started], "ms");
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    await rpc("tools/list", {});

    const timed = async (metric: string, name: string, args: Message) => {
      const samples = await measure(deps, options, async () => {
        const failure = toolFailure(await callTool(name, args));
        return failure === null ? { ok: true } : { ok: false, reason: failure };
      });
      record(report, metric, samples);
    };
    await timed("mcp.check_permissions_ms", "check_permissions", {});
    await timed("mcp.list_windows_ms", "list_windows", {});

    const apps = structuredList(await callTool("list_apps", {}), "apps");
    const target = apps.find((a) => (a.bundle_id ?? a.bundleId) === options.targetBundleId);
    const windows = structuredList(await callTool("list_windows", {}), "windows");
    const window = windows.find((w) => target !== undefined && w.pid === target.pid) ?? windows[0];
    if (window === undefined || typeof window.pid !== "number" || typeof window.window_id !== "number") {
      report.metrics["mcp.window_state_ms"] = summarize([], "ms", 1, "no window to read (list_windows was empty)");
    } else {
      await timed("mcp.window_state_ms", "get_window_state", { pid: window.pid, window_id: window.window_id });
    }
    const rss = deps.sampleRss(child.pid ?? 0);
    report.metrics["rss.mcp_tree_kb"] = summarize([rss.totalKb], "kB");
    report.metrics["rss.driver_kb"] =
      rss.driverKb === null ? summarize([], "kB", 0, "no cua-driver process found") : summarize([rss.driverKb], "kB");
  } finally {
    if (run !== undefined) await stop(run);
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** Benchmarks a Dev helper app that checkHelperApp accepted. */
export async function runBenchmark(app: string, options: BenchOptions, deps: BenchDeps): Promise<BenchReport> {
  const executableName = deps.bundleField(app, "CFBundleExecutable");
  if (executableName === null || executableName.includes("/")) throw new Error("the helper names no executable");
  const { cdhash, signing } = deps.signature(app);
  if (signing.mode === "ad-hoc") {
    deps.warn("warning: this helper is signed ad-hoc, so every rebuild gets a new macOS privacy entry and prompts.");
  }
  const report: BenchReport = {
    schema: REPORT_SCHEMA,
    startedAt: new Date().toISOString(),
    host: { platform: os.platform(), release: os.release(), arch: os.arch(), cpuModel: os.cpus()[0]?.model ?? "" },
    helper: {
      path: app,
      bundleId: DEV_HELPER_BUNDLE_ID,
      version: deps.bundleField(app, "CFBundleShortVersionString"),
      cdhash,
      signing,
    },
    driver: { version: deps.driverVersion(app) },
    config: plan(options).config,
    grants: { accessibility: null, screenRecording: null },
    metrics: {},
  };
  const executable = path.join(app, "Contents", "MacOS", executableName);
  await serviceMetrics(deps, options, executable, report);
  if (!options.skipMcp) await mcpMetrics(deps, options, executable, report);
  return report;
}

function scrubbedEnv(): NodeJS.ProcessEnv {
  const blocked = /^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)/;
  const kept = Object.entries(process.env).filter(([key]) => !blocked.test(key) && key !== "ELECTRON_RUN_AS_NODE");
  return Object.fromEntries(kept);
}

function run(command: string, args: string[], env: NodeJS.ProcessEnv = scrubbedEnv()) {
  return cp.spawnSync(command, args, { encoding: "utf8", env, timeout: 30_000 });
}

function codesignField(text: string, key: string): string | null {
  return new RegExp("^" + key + "=(.*)$", "m").exec(text)?.[1]?.trim() ?? null;
}

/** The process tree under pid (pgrep -P), then pid, rss and command name for each, never arguments. */
function sampleRss(pid: number): RssSample {
  const pids = [pid];
  for (let i = 0; i < pids.length && pids.length < 64; i += 1) {
    const children = run("/usr/bin/pgrep", ["-P", String(pids[i])]).stdout ?? "";
    pids.push(...children.split("\n").filter(Boolean).map(Number).filter(Number.isInteger));
  }
  const listing = run("/bin/ps", ["-o", "pid=,rss=,comm=", "-p", pids.join(",")]).stdout ?? "";
  let totalKb = 0;
  let driverKb: number | null = null;
  for (const line of listing.split("\n")) {
    const match = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
    if (match === null) continue;
    const kb = Number(match[2]);
    totalKb += kb;
    if (path.basename(match[3] ?? "") === "cua-driver") driverKb = (driverKb ?? 0) + kb;
  }
  return { totalKb, driverKb };
}

function macSignature(app: string): { cdhash: string | null; signing: Signing } {
  const verify = run("/usr/bin/codesign", ["--verify", "--strict", "--deep", app]);
  if (verify.status !== 0) throw new Error("codesign --verify --strict --deep refused " + app);
  const display = run("/usr/bin/codesign", ["-dvvv", app]).stderr ?? "";
  const requirement = run("/usr/bin/codesign", ["-d", "-r-", app]);
  const team = codesignField(display, "TeamIdentifier");
  const signed = team !== null && team !== "not set";
  return {
    cdhash: codesignField(display, "CDHash"),
    signing: {
      mode: signed ? "team" : "ad-hoc",
      team: signed ? team : null,
      designatedRequirement: /designated => (.*)/.exec(requirement.stdout + requirement.stderr)?.[1] ?? null,
    },
  };
}

export const macDeps: BenchDeps = {
  now: () => performance.now(),
  spawn: (executable, args) => cp.spawn(executable, args, { env: scrubbedEnv(), stdio: ["pipe", "pipe", "pipe"] }),
  bundleField: (app, key) => {
    const plist = path.join(app, "Contents", "Info.plist");
    if (process.platform !== "darwin") return plistString(fs.readFileSync(plist, "utf8"), key);
    const out = run("/usr/bin/plutil", ["-extract", key, "raw", "-o", "-", plist]);
    return out.status === 0 ? out.stdout.trim() || null : null;
  },
  signature: macSignature,
  driverVersion: (app) => {
    // Runs the bundled driver for its version string only, with an empty environment.
    const out = run(path.join(app, "Contents", "Resources", "cua-driver", "cua-driver"), ["--version"], {});
    return out.status === 0 ? out.stdout.trim().replace(/^cua-driver\s+/, "") || null : null;
  },
  sampleRss,
  warn: (line) => process.stderr.write(line + "\n"),
};

/** The build's own settings that pass through the scrubbed environment (docs/operations/computer-use-dev.md). */
const BUILD_SETTINGS = [
  "GOAT2_CUA_SIGN_IDENTITY",
  "GOAT2_MAC_SIGN_IDENTITY",
  "GOAT2_LOCAL_CUA_DRIVER",
  "GOAT2_HELPER_ARCH",
];
const BUILD_TIMEOUT_MS = 30 * 60_000;

function buildHelper(options: BenchOptions): string {
  const [script, ...args] = buildCommand(options);
  const env = scrubbedEnv();
  for (const name of BUILD_SETTINGS) {
    const value = process.env[name];
    if (value !== undefined) env[name] = value;
  }
  const out = cp.spawnSync(script ?? BUILD_SCRIPT, args, {
    encoding: "utf8",
    env,
    stdio: ["ignore", "pipe", "inherit"],
    timeout: BUILD_TIMEOUT_MS,
    killSignal: "SIGKILL",
  });
  if (out.error !== undefined) {
    throw new Error("scripts/build-computer-use-helper.sh did not finish: " + out.error.message);
  }
  const lines = (out.stdout ?? "").split("\n").filter((line) => line.trim() !== "");
  if (out.status !== 0 || lines.length === 0) throw new Error("scripts/build-computer-use-helper.sh failed");
  return lines[lines.length - 1] ?? "";
}

function usage(): string {
  const source = fs.readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n");
  return source.slice(1, 21).map((line) => line.replace(/^\/\/ ?/, "")).join("\n");
}

export async function main(argv: readonly string[], deps: BenchDeps = macDeps): Promise<number> {
  const options = parseArgs(argv);
  if (options.help) {
    process.stdout.write(usage() + "\n");
    return 0;
  }
  if (options.dryRun) {
    process.stdout.write(JSON.stringify(plan(options), null, 2) + "\n");
    return 0;
  }
  if (process.platform !== "darwin") throw new UsageError("the live benchmark runs on macOS only (--dry-run anywhere)");
  const app = checkHelperApp(options.helper ?? buildHelper(options), deps.bundleField);
  const report = await runBenchmark(app, options, deps);
  if (options.out !== undefined) fs.writeFileSync(options.out, JSON.stringify(report, null, 2) + "\n");
  if (options.json) process.stdout.write(JSON.stringify(report, null, 2) + "\n");
  else process.stdout.write(formatTable(report) + "\n");
  if (options.compare !== undefined) {
    const before = JSON.parse(fs.readFileSync(options.compare, "utf8")) as BenchReport;
    process.stdout.write("\n" + formatCompare(before, report) + "\n");
  }
  return 0;
}

// Real paths on both sides: a checkout reached through a symlink still runs as the entry point.
function isEntryPoint(): boolean {
  const argv1 = process.argv[1];
  if (argv1 === undefined) return false;
  try {
    return fs.realpathSync(argv1) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isEntryPoint()) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error: unknown) => {
      process.stderr.write("bench-cua-dev: " + (error instanceof Error ? error.message : String(error)) + "\n");
      process.exit(error instanceof UsageError ? 2 : 1);
    },
  );
}
