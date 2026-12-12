// ademark schema v2 (Part 14): one JSON run per (build, machine, scenario), judged against absolute budgets by
// gate.ts. Schema v1 (schema.ts) and its before/after diff (diff.ts) stay as they are: v1 files keep parsing and
// diffing; a v2 file is never read by the v1 parser, and v2 budgets never reach a v1 diff.
//
// Differences from v1: every metric keeps its samples, their median and their raw median absolute deviation (MAD,
// unscaled; reported, never gated); a run records the bench mode (trend or official), the registered machine it ran on
// (machines.json) and how the harness took it (app launches or merged values, scenario, interleave order, build label).
import { type MachineProfile, median, SchemaError } from "./schema.ts";
import { mad } from "./stats.ts";

export const SCHEMA_VERSION_V2 = 2 as const;

export type MetricUnitV2 = "s" | "ms" | "MB" | "MB/h" | "pct" | "tokens" | "count";

export interface MetricSpecV2 {
  readonly unit: MetricUnitV2;
  readonly label: string;
  /** Fails gate.ts when the median is above it. Absent: reported only. */
  readonly budgetMax?: number;
}

/** The Part 14 budgets. A9 and B2 are "== 0": nothing may be left behind or spent. */
export const METRICS_V2 = {
  A1_cold_start_s: { unit: "s", label: "cold start to first usable window", budgetMax: 1.75 },
  A2_relaunch_s: { unit: "s", label: "warm relaunch to first usable window", budgetMax: 0.95 },
  A3_thread_created_ms: { unit: "ms", label: "send to the new thread's first user row", budgetMax: 180 },
  A4_first_word_ms: { unit: "ms", label: "send to the first streamed word", budgetMax: 350 },
  A5_at_rest_mb: { unit: "MB", label: "memory at rest (app and host process trees)", budgetMax: 450 },
  A5b_idle_renderer_private_mb: { unit: "MB", label: "renderer private memory 60 s after going idle" },
  A6_idle_cpu_pct: { unit: "pct", label: "idle CPU of the app's processes (percent of one core)", budgetMax: 0.45 },
  A7_under_load_mb: { unit: "MB", label: "memory under load", budgetMax: 1450 },
  A8_typing_lag_p95_ms: { unit: "ms", label: "composer keydown to next frame, p95", budgetMax: 50 },
  C8_key_handler_p99_ms: { unit: "ms", label: "composer keydown handlers, p99", budgetMax: 4 },
  A9_ghost_weight_mb: { unit: "MB", label: "memory left behind after closing threads", budgetMax: 0 },
  A10_per_thread_mb: { unit: "MB", label: "memory per open thread", budgetMax: 4.5 },
  A11_long_thread_cold_ms: { unit: "ms", label: "open a long thread, cold, to first paint", budgetMax: 75 },
  A11_long_thread_cached_ms: { unit: "ms", label: "open a long thread, cached, to first paint", budgetMax: 16 },
  A12_soak_slope_mb_per_h: { unit: "MB/h", label: "memory growth over a soak (Theil-Sen slope)", budgetMax: 20 },
  B1_hello_tokens: { unit: "tokens", label: "tokens for a one-word hello turn" },
  B2_sidecall_tokens: { unit: "tokens", label: "tokens spent on side calls in that turn", budgetMax: 0 },
  GPU_iosurface_regions: { unit: "count", label: "IOSurface regions held at rest" },
  H1_host_announce_ms: { unit: "ms", label: "goat2-host spawn to start line" },
  H2_host_ready_ms: { unit: "ms", label: "goat2-host spawn to /health 200" },
  H3_host_rss_mb: { unit: "MB", label: "goat2-host process tree RSS once ready" },
  H4_host_children: { unit: "count", label: "processes under goat2-host once ready" },
} as const satisfies Record<string, MetricSpecV2>;

export type MetricIdV2 = keyof typeof METRICS_V2;
export const METRIC_IDS_V2 = Object.keys(METRICS_V2) as MetricIdV2[];
/** The one metric that may be negative: a soak whose memory shrinks has a negative slope. */
export const SIGNED_METRICS_V2: ReadonlySet<MetricIdV2> = new Set<MetricIdV2>(["A12_soak_slope_mb_per_h"]);

export interface MeasurementV2 {
  /** The median of samples. */
  readonly value: number;
  /** Median absolute deviation of samples from value (unscaled). */
  readonly mad: number;
  readonly samples: readonly number[];
}

/** trend: recorded and compared over time, budgets reported; official: a clean registered machine, budgets enforced. */
export type BenchMode = "trend" | "official";
export const BENCH_MODES: readonly BenchMode[] = ["trend", "official"];

export interface HarnessInfo {
  /** app: run.ts --mode app launches; merge: values another tool measured, merged with --merge. */
  readonly kind: "app" | "merge";
  /** The app scenario (startup, first-word, typing, soak), or null. */
  readonly scenario: string | null;
  /** single: one build; ABAB: two builds interleaved, each with the same number of samples. */
  readonly order: "single" | "ABAB";
  /** With ABAB: which build this run describes. */
  readonly build: "A" | "B" | null;
  /** Samples per metric this run took. */
  readonly samples: number;
}

export interface BenchRunV2 {
  readonly schemaVersion: typeof SCHEMA_VERSION_V2;
  readonly sha: string;
  readonly capturedAt: string;
  readonly mode: BenchMode;
  /** The machines.json id this machine matched, or null for an unregistered machine. */
  readonly machineId: string | null;
  readonly machine: MachineProfile;
  readonly harness: HarnessInfo;
  readonly metrics: Partial<Record<MetricIdV2, MeasurementV2>>;
}

/** The commit a dry run records (fake-app.ts, never a build). */
export const DRY_RUN_SHA_V2 = "0".repeat(40);

export function measurementV2(samples: readonly number[]): MeasurementV2 {
  return { value: median(samples), mad: mad(samples), samples: [...samples] };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function onlyKeys(where: string, value: Record<string, unknown>, allowed: readonly string[]): void {
  for (const key of Object.keys(value)) {
    if (!allowed.includes(key)) throw new SchemaError(where + ": unknown key " + key);
  }
}

function finite(where: string, value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) throw new SchemaError(where + ": not a finite number");
  return value;
}

function text(where: string, value: unknown): string {
  if (typeof value !== "string" || value === "") throw new SchemaError(where + ": not a non-empty string");
  return value;
}

function parseMachine(value: unknown): MachineProfile {
  if (!isRecord(value)) throw new SchemaError("machine: not an object");
  onlyKeys("machine", value, ["os", "osRelease", "arch", "cpuModel", "cpuCount", "memoryMb"]);
  return {
    os: text("machine.os", value.os),
    osRelease: text("machine.osRelease", value.osRelease),
    arch: text("machine.arch", value.arch),
    cpuModel: text("machine.cpuModel", value.cpuModel),
    cpuCount: finite("machine.cpuCount", value.cpuCount),
    memoryMb: finite("machine.memoryMb", value.memoryMb),
  };
}

function parseHarness(value: unknown): HarnessInfo {
  if (!isRecord(value)) throw new SchemaError("harness: not an object");
  onlyKeys("harness", value, ["kind", "scenario", "order", "build", "samples"]);
  if (value.kind !== "app" && value.kind !== "merge") throw new SchemaError("harness.kind: not app or merge");
  if (value.scenario !== null && typeof value.scenario !== "string") throw new SchemaError("harness.scenario: not a string or null");
  if (value.order !== "single" && value.order !== "ABAB") throw new SchemaError("harness.order: not single or ABAB");
  if (value.build !== null && value.build !== "A" && value.build !== "B") throw new SchemaError("harness.build: not A, B or null");
  if ((value.order === "ABAB") !== (value.build !== null)) throw new SchemaError("harness.build: set exactly when order is ABAB");
  const samples = finite("harness.samples", value.samples);
  if (!Number.isInteger(samples) || samples < 1) throw new SchemaError("harness.samples: not a whole number >= 1");
  return { kind: value.kind, scenario: value.scenario, order: value.order, build: value.build, samples };
}

function parseMeasurement(id: string, value: unknown): MeasurementV2 {
  if (!isRecord(value)) throw new SchemaError("metrics." + id + ": not an object");
  onlyKeys("metrics." + id, value, ["value", "mad", "samples"]);
  if (!Array.isArray(value.samples) || value.samples.length === 0) throw new SchemaError("metrics." + id + ".samples: not a non-empty array");
  const samples = value.samples.map((s, i) => finite("metrics." + id + ".samples[" + i + "]", s));
  if (!SIGNED_METRICS_V2.has(id as MetricIdV2) && samples.some((s) => s < 0)) throw new SchemaError("metrics." + id + ".samples: negative");
  const v = finite("metrics." + id + ".value", value.value);
  const m = finite("metrics." + id + ".mad", value.mad);
  const expected = measurementV2(samples);
  if (Math.abs(expected.value - v) > 1e-9) throw new SchemaError("metrics." + id + ".value: not the median of its samples");
  if (Math.abs(expected.mad - m) > 1e-9) throw new SchemaError("metrics." + id + ".mad: not the MAD of its samples");
  return { value: v, mad: m, samples };
}

/** Validates parsed JSON as a schema v2 run; throws SchemaError naming the first problem. */
export function parseBenchRunV2(value: unknown): BenchRunV2 {
  if (!isRecord(value)) throw new SchemaError("run: not an object");
  if (value.schemaVersion !== SCHEMA_VERSION_V2) {
    throw new SchemaError("schemaVersion: expected " + SCHEMA_VERSION_V2 + ", got " + JSON.stringify(value.schemaVersion));
  }
  onlyKeys("run", value, ["schemaVersion", "sha", "capturedAt", "mode", "machineId", "machine", "harness", "metrics"]);
  const sha = text("sha", value.sha);
  if (!/^[0-9a-f]{40}$/u.test(sha)) throw new SchemaError("sha: not 40 lowercase hex characters");
  const capturedAt = text("capturedAt", value.capturedAt);
  if (Number.isNaN(Date.parse(capturedAt))) throw new SchemaError("capturedAt: not a date");
  if (value.mode !== "trend" && value.mode !== "official") throw new SchemaError("mode: not trend or official");
  if (value.machineId !== null && typeof value.machineId !== "string") throw new SchemaError("machineId: not a string or null");
  if (value.mode === "official" && value.machineId === null) throw new SchemaError("mode: official needs a registered machineId");
  if (value.mode === "official" && sha === DRY_RUN_SHA_V2) throw new SchemaError("mode: a dry run is never official");
  if (!isRecord(value.metrics)) throw new SchemaError("metrics: not an object");
  const metrics: Partial<Record<MetricIdV2, MeasurementV2>> = {};
  for (const [id, m] of Object.entries(value.metrics)) {
    if (!(id in METRICS_V2)) throw new SchemaError("metrics: unknown metric " + id);
    metrics[id as MetricIdV2] = parseMeasurement(id, m);
  }
  return {
    schemaVersion: SCHEMA_VERSION_V2,
    sha,
    capturedAt,
    mode: value.mode,
    machineId: value.machineId,
    machine: parseMachine(value.machine),
    harness: parseHarness(value.harness),
    metrics,
  };
}

/** Reads a run file of either schema version: v1 runs go to diff.ts, v2 runs to gate.ts. */
export function schemaVersionOf(value: unknown): 1 | 2 | null {
  if (!isRecord(value)) return null;
  return value.schemaVersion === 1 ? 1 : value.schemaVersion === 2 ? 2 : null;
}

