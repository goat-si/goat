// The marks a packaged GOAT 2 desktop app writes in bench mode (apps/desktop/src/bench/), and what one launch's marks
// measure. One NDJSON line per mark:
//   {"v":1,"mark":"<name>","t":"<process.hrtime.bigint() of the app's main process, decimal ns>","pid":<n>,"data":{...}}
// t is a decimal string and every difference is taken in BigInt, so no precision is lost however long the machine has
// been up. t only times process-level marks (A1, A2) against the harness's own hrtime at spawn; renderer timings (A3,
// A4, A8, C8) come as durations the preload measured on one renderer clock, in data.
//
// Clock calibration: libuv's hrtime is the system monotonic clock on macOS, Linux and Windows, so the app's t and the
// harness's spawn time are on one clock. Each launch checks it: process-start's t minus its uptimeMs (the process'
// creation as Node saw it) must not precede the spawn by more than CALIBRATION_SLACK_NS, and process-start must come
// after the spawn. A miss fails the sample.
import { percentile, theilSenSlope } from "./stats.ts";

export const MARK_WIRE_VERSION = 1;

/** Every mark name the app may write (apps/desktop/src/bench/benchMarks.ts BENCH_MARK_NAMES). */
export const MARK_NAMES = [
  "process-start",
  "ready-to-show",
  "first-usable-window",
  "send",
  "thread-created",
  "first-word",
  "key-timings",
  "idle-sample",
  "mem-sample",
  "scenario-done",
  "scenario-error",
] as const;
export type MarkName = (typeof MARK_NAMES)[number];

export interface Mark {
  readonly mark: MarkName;
  /** process.hrtime.bigint() in the app's main process when main wrote or received the mark. */
  readonly t: bigint;
  readonly pid: number;
  readonly data: Readonly<Record<string, unknown>>;
}

export class MarkError extends Error {}

/** Parses one NDJSON mark line; throws MarkError naming what is wrong. */
export function parseMarkLine(line: string): Mark {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    throw new MarkError("not JSON: " + line.slice(0, 120));
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new MarkError("not an object");
  const o = value as Record<string, unknown>;
  for (const key of Object.keys(o)) if (!["v", "mark", "t", "pid", "data"].includes(key)) throw new MarkError("unknown key " + key);
  if (o.v !== MARK_WIRE_VERSION) throw new MarkError("v: expected " + MARK_WIRE_VERSION);
  if (typeof o.mark !== "string" || !(MARK_NAMES as readonly string[]).includes(o.mark)) throw new MarkError("unknown mark " + String(o.mark));
  if (typeof o.t !== "string" || !/^\d{1,30}$/u.test(o.t)) throw new MarkError(o.mark + ": t is not a decimal string");
  if (typeof o.pid !== "number" || !Number.isInteger(o.pid) || o.pid <= 0) throw new MarkError(o.mark + ": pid is not a positive integer");
  const data = o.data ?? {};
  if (typeof data !== "object" || data === null || Array.isArray(data)) throw new MarkError(o.mark + ": data is not an object");
  return { mark: o.mark as MarkName, t: BigInt(o.t), pid: o.pid, data: data as Record<string, unknown> };
}

/** Splits a byte stream into complete lines; keeps the unfinished tail for the next chunk. */
export class MarkLineSplitter {
  private pending = "";
  push(chunk: string): string[] {
    this.pending += chunk;
    const lines = this.pending.split("\n");
    this.pending = lines.pop() ?? "";
    return lines.filter((l) => l.trim() !== "");
  }
}

export const NS_PER_MS = 1_000_000n;
export const CALIBRATION_SLACK_NS = 50n * NS_PER_MS;

/** b - a in milliseconds, exact to the nanosecond before the one conversion to a number. */
export function msBetween(a: bigint, b: bigint): number {
  const ns = b - a;
  return Number(ns / NS_PER_MS) + Number(ns % NS_PER_MS) / 1e6;
}

function first(marks: readonly Mark[], name: MarkName): Mark | undefined {
  return marks.find((m) => m.mark === name);
}

function num(mark: Mark, key: string): number {
  const value = mark.data[key];
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) throw new MarkError(mark.mark + ": data." + key + " is not a finite number >= 0");
  return value;
}

function nums(mark: Mark, key: string): number[] {
  const value = mark.data[key];
  if (!Array.isArray(value) || value.some((v) => typeof v !== "number" || !Number.isFinite(v) || v < 0)) {
    throw new MarkError(mark.mark + ": data." + key + " is not an array of finite numbers >= 0");
  }
  return value as number[];
}

/** Fails when the app's hrtime and the harness's spawn time are not on one clock (see the header). */
export function checkClockCalibration(spawnT: bigint, marks: readonly Mark[]): void {
  const start = first(marks, "process-start");
  if (start === undefined) throw new MarkError("no process-start mark");
  const uptimeNs = BigInt(Math.round(num(start, "uptimeMs") * 1e6));
  const created = start.t - uptimeNs;
  if (start.t < spawnT) throw new MarkError("clock calibration miss: process-start is " + msBetween(start.t, spawnT).toFixed(1) + " ms before the spawn");
  if (created < spawnT - CALIBRATION_SLACK_NS) {
    throw new MarkError("clock calibration miss: the app's process began " + msBetween(created, spawnT).toFixed(1) + " ms before the spawn");
  }
}

/** One launch's numbers. Each field is present only when the launch measured it. */
export interface LaunchMeasures {
  /** Spawn to first-usable-window, in seconds (A1 for a cold launch, A2 for a warm one). */
  readonly toUsableS: number;
  readonly threadCreatedMs?: number;
  readonly firstWordMs?: number;
  readonly rendererPrivateMb?: number;
  readonly appCpuPct?: number;
  readonly typingLagP95Ms?: number;
  readonly keyHandlerP99Ms?: number;
  readonly soakSlopeMbPerH?: number;
}

/** What a scenario must produce, so a launch that lost a mark fails instead of measuring less. */
export const SCENARIO_MARKS: Readonly<Record<string, readonly MarkName[]>> = {
  startup: ["process-start", "ready-to-show", "first-usable-window", "idle-sample", "scenario-done"],
  "first-word": ["process-start", "ready-to-show", "first-usable-window", "send", "thread-created", "first-word", "key-timings", "idle-sample", "scenario-done"],
  typing: ["process-start", "ready-to-show", "first-usable-window", "key-timings", "idle-sample", "scenario-done"],
  // A soak never ends by itself: the harness stops it after --soak-minutes.
  soak: ["process-start", "ready-to-show", "first-usable-window", "mem-sample"],
};
export const SCENARIOS = Object.keys(SCENARIO_MARKS);

/** The marks every relaunch needs: only the time to a usable window is taken from it. */
export const RELAUNCH_MARKS: readonly MarkName[] = ["process-start", "first-usable-window"];

/** Derives one launch's numbers from its marks; throws MarkError when a mark the scenario needs is missing or bad. */
export function measureLaunch(spawnT: bigint, marks: readonly Mark[], required: readonly MarkName[]): LaunchMeasures {
  const error = first(marks, "scenario-error");
  if (error !== undefined) throw new MarkError("the app reported scenario-error: " + String(error.data.reason ?? "no reason"));
  for (const name of required) if (first(marks, name) === undefined) throw new MarkError("missing mark " + name);
  checkClockCalibration(spawnT, marks);
  const usable = first(marks, "first-usable-window") as Mark;
  const out: { -readonly [K in keyof LaunchMeasures]: LaunchMeasures[K] } = { toUsableS: msBetween(spawnT, usable.t) / 1000 };
  const created = first(marks, "thread-created");
  if (created !== undefined) out.threadCreatedMs = num(created, "sinceSendMs");
  const word = first(marks, "first-word");
  if (word !== undefined) out.firstWordMs = num(word, "sinceSendMs");
  const idle = first(marks, "idle-sample");
  if (idle !== undefined) {
    out.rendererPrivateMb = num(idle, "rendererPrivateKb") / 1024;
    out.appCpuPct = num(idle, "appCpuPct");
  }
  const keys = first(marks, "key-timings");
  if (keys !== undefined) {
    const frame = nums(keys, "frameMs");
    const handler = nums(keys, "handlerMs");
    if (frame.length === 0 || handler.length === 0) throw new MarkError("key-timings: no keystrokes were timed");
    out.typingLagP95Ms = percentile(frame, 95);
    out.keyHandlerP99Ms = percentile(handler, 99);
  }
  const mem = marks.filter((m) => m.mark === "mem-sample");
  if (mem.length > 0) {
    if (mem.length < 3) throw new MarkError("soak: " + mem.length + " mem-sample marks, at least 3 needed for a slope");
    const t0 = (mem[0] as Mark).t;
    out.soakSlopeMbPerH = theilSenSlope(mem.map((m) => ({ x: msBetween(t0, m.t) / 3_600_000, y: num(m, "appWorkingSetKb") / 1024 })));
  }
  return out;
}

