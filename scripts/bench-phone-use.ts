#!/usr/bin/env node
// Phone Use benchmark: latency of each kind of call and steps per second (docs/operations/phone-use-bench.md).
// A phone is only driven through GOAT, so this script holds no token and opens no connection. It prints a
// goat_screen_run cell, GOAT runs the cell with all its guards, and this script turns the returned JSON into a report.
//
//   node scripts/bench-phone-use.ts --dry-run                       print the plan, start nothing
//   node scripts/bench-phone-use.ts --mock                          run the same cell against a seeded fake phone
//   node scripts/bench-phone-use.ts --cell [--input --app <id>]     print the cell for a real phone
//   node scripts/bench-phone-use.ts --samples a.json [--samples b.json]   report the JSON that cells returned
//
// Options:
//   --iterations <n>   measured rounds per cell (default 5); --warmup <n> unmeasured rounds first (default 1)
//   --input            also send input: open --app, swipe up and down, a batch, Home. Without it the run only reads.
//   --app <id>         bundle or package ID that --input opens; pick one where swiping changes nothing
//   --device <id>      phone for --cell (default: GOAT's default phone); it never appears in a report
//   --seed <n>         seed of --mock (default 1)
//   --out <file.json>  write the report; --compare <before.json> prints before and after; --json prints the report JSON
import * as fs from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

export const SAMPLES_SCHEMA = "goat2.phone-bench-samples/1";
export const REPORT_SCHEMA = "goat2.phone-bench/1";
/** Limits of one screen cell (crates/goat2-screen-cell/src/protocol.rs). */
export const CELL_CALLS_MAX = 64;
export const CELL_WALL_MS = 120_000;
/** No new step starts after this, so the cell can still release control and return. */
const BUDGET_MS = 100_000;
const CELL_FILE = path.join(import.meta.dirname, "bench", "phone-use", "cell.js");

export interface Step {
  name: string;
  method: string;
  args: unknown[];
}
export interface Config {
  iterations: number;
  warmup: number;
  steps: string[];
}
export interface Sample {
  step: string;
  ms: number;
  ok: boolean;
  code?: string;
  unconfirmed?: boolean;
}
export interface Samples {
  schema: typeof SAMPLES_SCHEMA;
  source: "mock" | "phone";
  config: Config;
  wallMs: number;
  stopped: "budget" | "failures" | null;
  samples: Sample[];
}
/** Times are of successful calls only. */
export interface StepSummary {
  n: number;
  min: number | null;
  p50: number | null;
  p95: number | null;
  max: number | null;
  unconfirmed: number;
  failures: Record<string, number>;
}
export interface Report {
  schema: typeof REPORT_SCHEMA;
  source: Samples["source"];
  config: Config;
  cells: number;
  stopped: string[];
  wallMs: number;
  stepsPerSecond: number | null;
  steps: Record<string, StepSummary>;
}
export interface Options {
  mode: "dry-run" | "mock" | "cell" | "samples" | "help";
  iterations: number;
  warmup: number;
  input: boolean;
  app?: string;
  device?: string;
  seed: number;
  samples: string[];
  out?: string;
  compare?: string;
  json: boolean;
}

export class UsageError extends Error {}

export function parseArgs(argv: readonly string[]): Options {
  const options: Options = { mode: "help", iterations: 5, warmup: 1, input: false, seed: 1, samples: [], json: false };
  const modes = new Set<Options["mode"]>();
  for (let i = 0; i < argv.length; i++) {
    const flag = argv[i] as string;
    const text = () => {
      const next = argv[++i];
      if (next === undefined || next === "" || next.startsWith("--")) throw new UsageError(flag + " needs a value");
      return next;
    };
    const whole = (min: number) => {
      const value = Number(text());
      if (!Number.isSafeInteger(value) || value < min) throw new UsageError(flag + " needs a whole number of at least " + min);
      return value;
    };
    if (flag === "--dry-run") modes.add("dry-run");
    else if (flag === "--mock") modes.add("mock");
    else if (flag === "--cell") modes.add("cell");
    else if (flag === "--samples") {
      modes.add("samples");
      options.samples.push(text());
    } else if (flag === "--help" || flag === "-h") return { ...options, mode: "help" };
    else if (flag === "--iterations") options.iterations = whole(1);
    else if (flag === "--warmup") options.warmup = whole(0);
    else if (flag === "--seed") options.seed = whole(0);
    else if (flag === "--input") options.input = true;
    else if (flag === "--app") options.app = text();
    else if (flag === "--device") options.device = text();
    else if (flag === "--out") options.out = text();
    else if (flag === "--compare") options.compare = text();
    else if (flag === "--json") options.json = true;
    else throw new UsageError("unknown option " + flag);
  }
  if (modes.size !== 1) throw new UsageError("choose one of --dry-run, --mock, --cell and --samples");
  options.mode = [...modes][0] as Options["mode"];
  if (options.input && options.app === undefined) throw new UsageError("--input needs --app, the app it opens and swipes in");
  if (!options.input && options.app !== undefined) throw new UsageError("--app needs --input");
  if ((options.out !== undefined || options.compare !== undefined || options.json) && options.mode !== "mock" && options.mode !== "samples")
    throw new UsageError("--out, --compare and --json need a report, from --mock or --samples");
  if (options.mode !== "samples") {
    const calls = callsOf(options);
    if (calls > CELL_CALLS_MAX)
      throw new UsageError(calls + " calls do not fit in one cell (" + CELL_CALLS_MAX + "); run several cells and pass each result with --samples");
  }
  return options;
}

/** The fixed step list. Reading comes first, so a run without --input is its prefix. */
export function stepsOf(options: Pick<Options, "input" | "app">): Step[] {
  const reads: Step[] = [
    { name: "describe", method: "describe", args: [] },
    { name: "observe", method: "observe", args: [{ screenshot: false }] },
    { name: "observe_picture", method: "observe", args: [{ screenshot: true }] },
  ];
  if (!options.input) return reads;
  const upper = { x: 200, y: 300 };
  const lower = { x: 200, y: 550 };
  const inApp = { method: "assert", args: { foregroundBundle: options.app } };
  return [
    ...reads,
    { name: "open_app", method: "openApp", args: [options.app] },
    { name: "swipe_up", method: "swipe", args: [lower, upper, { durationMs: 200 }] },
    { name: "swipe_down", method: "swipe", args: [upper, lower, { durationMs: 200 }] },
    { name: "batch_of_3", method: "batch", args: [[inApp, { method: "observe" }, inApp]] },
    { name: "press_home", method: "press", args: ["home"] },
  ];
}

/** Calls of one cell: the binding, every step, and claiming and releasing control. */
export function callsOf(options: Pick<Options, "input" | "app" | "iterations" | "warmup">): number {
  return 1 + (options.iterations + options.warmup) * stepsOf(options).length + (options.input ? 2 : 0);
}

export function cellSource(options: Options, source: Samples["source"]): string {
  const steps = stepsOf(options);
  const bench = {
    source,
    ...(options.device !== undefined ? { deviceId: options.device } : {}),
    input: options.input,
    iterations: options.iterations,
    warmup: options.warmup,
    budgetMs: BUDGET_MS,
    steps,
    config: { iterations: options.iterations, warmup: options.warmup, steps: steps.map((step) => step.name) } satisfies Config,
  };
  return "const BENCH = " + JSON.stringify(bench) + ";\n" + fs.readFileSync(CELL_FILE, "utf8");
}

/** Typical times for the fake phone. They only have to be fixed, not true. */
const MOCK_MS: Record<string, number> = { describe: 4, observe: 60, openApp: 400, swipe: 220, batch: 150, press: 80 };

export interface MockPhone {
  screen: { phone(deviceId?: string): Promise<Record<string, (...args: unknown[]) => Promise<unknown>>> };
  clock: { now(): number };
  calls: string[];
}

/** A phone whose clock moves only while a call runs, by an amount that depends on the seed alone. */
export function mockPhone(seed: number, answer: (method: string, call: number) => unknown = () => ({ verdict: "confirmed" })): MockPhone {
  let state = seed >>> 0;
  const random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
  let now = 1_000_000;
  const calls: string[] = [];
  const call = (method: string) => async (...args: unknown[]) => {
    calls.push(method);
    const picture = (args[0] as { screenshot?: boolean } | undefined)?.screenshot === true ? 90 : 0;
    now += Math.round(((MOCK_MS[method] ?? 0) + picture) * (0.8 + 0.4 * random()));
    const reply = answer(method, calls.length);
    if (reply instanceof Error) throw reply;
    return reply;
  };
  const methods = ["describe", "observe", "openApp", "swipe", "batch", "press", "claimControl", "releaseControl"];
  return { screen: { phone: async () => Object.fromEntries(methods.map((method) => [method, call(method)])) }, clock: { now: () => now }, calls };
}

/** Runs a printed cell here, against `phone` in place of GOAT. */
export async function runCell(source: string, phone: MockPhone): Promise<Samples> {
  const AsyncFunction = (async () => {}).constructor as new (...args: string[]) => (screen: unknown, date: unknown) => Promise<unknown>;
  const result = await new AsyncFunction("screen", "Date", source)(phone.screen, phone.clock);
  return parseSamples(result, "the mock run");
}

/** Checks JSON that a person pasted from a cell result, before any number of it is used. */
export function parseSamples(value: unknown, where: string): Samples {
  const bad = (what: string): never => {
    throw new UsageError(where + ": " + what);
  };
  const v = value as Partial<Samples> | null;
  if (v === null || typeof v !== "object" || v.schema !== SAMPLES_SCHEMA) return bad("not the JSON a benchmark cell returned (" + SAMPLES_SCHEMA + ")");
  const time = (n: unknown) => typeof n === "number" && Number.isFinite(n) && n >= 0;
  const config = v.config;
  if (v.source !== "mock" && v.source !== "phone") return bad("unknown source");
  if (!config || !Array.isArray(config.steps) || !time(config.iterations) || !time(config.warmup) || !time(v.wallMs)) return bad("config or wallMs is missing");
  if (!Array.isArray(v.samples)) return bad("samples are missing");
  for (const sample of v.samples)
    if (!sample || !config.steps.includes(sample.step) || !time(sample.ms) || typeof sample.ok !== "boolean") return bad("a sample is damaged");
  return v as Samples;
}

/** Nearest rank, so every reported number is a time that was measured. */
export function percentile(sorted: readonly number[], q: number): number | null {
  return sorted.length === 0 ? null : (sorted[Math.max(0, Math.ceil(q * sorted.length) - 1)] as number);
}

export function reportOf(runs: readonly Samples[]): Report {
  const first = runs[0];
  if (first === undefined) throw new UsageError("no samples");
  for (const run of runs)
    if (run.source !== first.source || JSON.stringify(run.config) !== JSON.stringify(first.config)) throw new UsageError("these samples come from different settings; report them one by one");
  const all = runs.flatMap((run) => run.samples);
  const steps: Report["steps"] = {};
  for (const name of first.config.steps) {
    const own = all.filter((sample) => sample.step === name);
    const times = own.filter((sample) => sample.ok).map((sample) => sample.ms).sort((a, b) => a - b);
    const failures: Record<string, number> = {};
    for (const sample of own) if (!sample.ok) failures[sample.code ?? "error"] = (failures[sample.code ?? "error"] ?? 0) + 1;
    steps[name] = {
      n: times.length,
      min: percentile(times, 0),
      p50: percentile(times, 0.5),
      p95: percentile(times, 0.95),
      max: percentile(times, 1),
      unconfirmed: own.filter((sample) => sample.ok && sample.unconfirmed === true).length,
      failures,
    };
  }
  const wallMs = runs.reduce((sum, run) => sum + run.wallMs, 0);
  const done = all.filter((sample) => sample.ok).length;
  return {
    schema: REPORT_SCHEMA,
    source: first.source,
    config: first.config,
    cells: runs.length,
    stopped: runs.flatMap((run) => (run.stopped === null ? [] : [run.stopped])),
    wallMs,
    stepsPerSecond: wallMs > 0 ? Math.round((done / wallMs) * 100_000) / 100 : null,
    steps,
  };
}

const shown = (value: number | null) => (value === null ? "-" : String(value));

function table(rows: readonly string[][]): string {
  const widths = (rows[0] as string[]).map((_, column) => Math.max(...rows.map((row) => (row[column] as string).length)));
  return rows.map((row) => row.map((cell, column) => (column === 0 ? cell.padEnd(widths[column] as number) : cell.padStart(widths[column] as number))).join("  ").trimEnd()).join("\n") + "\n";
}

export function formatReport(report: Report): string {
  const rows = Object.entries(report.steps).map(([name, s]) => {
    const failures = Object.entries(s.failures).map(([code, count]) => code + " x" + count).join(", ");
    return [name, String(s.n), shown(s.min), shown(s.p50), shown(s.p95), shown(s.max), String(s.unconfirmed), failures || "0"];
  });
  const lines = [
    report.source === "mock" ? "Fake phone: these numbers check the script and say nothing about a real phone." : "Real phone, times in ms with a resolution of 1 ms.",
    "Steps per second: " + shown(report.stepsPerSecond) + " (" + report.cells + " cell(s), " + report.wallMs + " ms)",
    ...report.stopped.map((why) => "INCOMPLETE: a cell stopped early (" + (why === "budget" ? "out of time" : "three failures in a row") + ")."),
  ];
  return lines.join("\n") + "\n" + table([["step", "n", "min", "p50", "p95", "max", "unconfirmed", "failed"], ...rows]);
}

export function formatCompare(before: Report, after: Report): string {
  if (before.source !== after.source || JSON.stringify(before.config) !== JSON.stringify(after.config))
    throw new UsageError("--compare needs a report with the same source and settings");
  const change = (a: number | null, b: number | null) => (a === null || b === null || a === 0 ? "-" : (b >= a ? "+" : "") + (((b - a) / a) * 100).toFixed(1) + "%");
  const rows = Object.keys(after.steps).map((name) => {
    const [a, b] = [before.steps[name] as StepSummary, after.steps[name] as StepSummary];
    return [name, shown(a.p50), shown(b.p50), change(a.p50, b.p50), shown(a.p95), shown(b.p95), change(a.p95, b.p95)];
  });
  rows.push(["steps/s", shown(before.stepsPerSecond), shown(after.stepsPerSecond), change(before.stepsPerSecond, after.stepsPerSecond), "", "", ""]);
  return table([["step", "p50 before", "after", "change", "p95 before", "after", "change"], ...rows]);
}

function readJson(file: string): unknown {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (error) {
    throw new UsageError("cannot read " + file + ": " + (error as Error).message);
  }
}

export async function main(argv: readonly string[], write: (text: string) => void): Promise<void> {
  const options = parseArgs(argv);
  if (options.mode === "help") {
    const source = fs.readFileSync(import.meta.filename, "utf8").split("\n").slice(1);
    write(source.slice(0, source.findIndex((line) => !line.startsWith("//"))).map((line) => line.replace(/^\/\/ ?/, "")).join("\n") + "\n");
    return;
  }
  if (options.mode === "dry-run") {
    const steps = stepsOf(options).map((step) => step.name);
    write(JSON.stringify({ steps, iterations: options.iterations, warmup: options.warmup, sendsInput: options.input, callsPerCell: callsOf(options), callLimit: CELL_CALLS_MAX }, null, 2) + "\n");
    return;
  }
  if (options.mode === "cell") {
    write("// Run with goat_screen_run and limits {\"cellWallMs\": " + CELL_WALL_MS + "}. Save the returned JSON for --samples.\n" + cellSource(options, "phone"));
    return;
  }
  const runs =
    options.mode === "mock"
      ? [await runCell(cellSource(options, "mock"), mockPhone(options.seed))]
      : options.samples.map((file) => parseSamples(readJson(file), file));
  const report = reportOf(runs);
  let compared = "";
  if (options.compare !== undefined) {
    const before = readJson(options.compare) as Report;
    if (before?.schema !== REPORT_SCHEMA) throw new UsageError(options.compare + " is not a " + REPORT_SCHEMA + " report");
    compared = "\n" + formatCompare(before, report);
  }
  if (options.out !== undefined) fs.writeFileSync(options.out, JSON.stringify(report, null, 2) + "\n");
  write(options.json ? JSON.stringify(report, null, 2) + "\n" : formatReport(report) + compared);
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2), (text) => process.stdout.write(text)).catch((error: unknown) => {
    process.stderr.write((error instanceof UsageError ? error.message + " (--help lists the options)" : String((error as Error)?.stack ?? error)) + "\n");
    process.exitCode = error instanceof UsageError ? 2 : 1;
  });
}
