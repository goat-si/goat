// ademark bench run schema (schemaVersion 1): one JSON file per (commit, machine) capture, compared by diff.ts.
// Strict on purpose: an unknown key, an unknown metric, a non-finite value or a value that is not the median of its
// samples is refused, so a baseline cannot drift silently between Wave 1 slices.
export const SCHEMA_VERSION = 1 as const;

export type MetricUnit = "s" | "ms" | "MB" | "pct" | "tokens" | "count";

/** How a metric fails a before/after comparison. Metrics without a gate or budget are reported only. */
export type MetricGate =
  /** Fails when after > before * (1 + maxPct / 100). */
  | { readonly kind: "relative"; readonly maxPct: number }
  /** Fails when after - before > maxDelta (in the metric's unit). */
  | { readonly kind: "absolute"; readonly maxDelta: number };

export interface MetricSpec {
  readonly unit: MetricUnit;
  readonly label: string;
  readonly gate?: MetricGate;
  /** Fails when after > max, whatever the baseline was. */
  readonly budgetMax?: number;
}

export const METRICS = {
  A1_cold_start_s: { unit: "s", label: "cold start to first usable window", gate: { kind: "relative", maxPct: 5 } },
  A2_relaunch_s: { unit: "s", label: "warm relaunch to usable window" },
  A4_first_word_ms: { unit: "ms", label: "send to first streamed word" },
  A5_at_rest_mb: { unit: "MB", label: "memory at rest (all GOAT processes)", gate: { kind: "absolute", maxDelta: 30 } },
  A6_idle_cpu_pct: { unit: "pct", label: "idle CPU (percent of one core)", gate: { kind: "absolute", maxDelta: 0.15 } },
  A7_under_load_mb: { unit: "MB", label: "memory under load" },
  A8_typing_lag_p95_ms: { unit: "ms", label: "composer typing lag p95" },
  A9_ghost_weight_mb: { unit: "MB", label: "memory left behind after closing threads", budgetMax: 0 },
  A10_per_thread_mb: { unit: "MB", label: "memory per open thread" },
  A11_long_thread_ms: { unit: "ms", label: "open a long thread to first paint" },
  B1_hello_tokens: { unit: "tokens", label: "tokens for a one-word hello turn" },
  B1_sidecall_tokens: { unit: "tokens", label: "tokens spent on side calls in that turn", budgetMax: 0 },
  GPU_iosurface_regions: { unit: "count", label: "IOSurface regions held at rest" },
  H1_host_announce_ms: { unit: "ms", label: "goat2-host spawn to start line" },
  H2_host_ready_ms: { unit: "ms", label: "goat2-host spawn to /health 200" },
  H3_host_rss_mb: { unit: "MB", label: "goat2-host process tree RSS once ready" },
  H4_host_children: { unit: "count", label: "processes under goat2-host once ready" },
} as const satisfies Record<string, MetricSpec>;

export type MetricId = keyof typeof METRICS;
export const METRIC_IDS = Object.keys(METRICS) as MetricId[];

/** The metrics run.ts --mode host-boot measures; a --merge replaces all of them together. */
export const HOST_BOOT_METRIC_IDS: readonly MetricId[] = ["H1_host_announce_ms", "H2_host_ready_ms", "H3_host_rss_mb", "H4_host_children"];

/**
 * The commit a run.ts --dry-run records: it boots fake-host.ts and measures no commit. diff.ts refuses it as a
 * baseline (or as the after side) unless both runs are dry and --allow-dry-run says this is a harness check.
 */
export const DRY_RUN_SHA = "0".repeat(40);

export interface Measurement {
  /** The reported value: the median of samples when samples are given. */
  readonly value: number;
  readonly samples?: readonly number[];
}

/** What identifies a machine for comparison. No host name or user name: runs are shared in pull requests. */
export interface MachineProfile {
  readonly os: string;
  readonly osRelease: string;
  readonly arch: string;
  readonly cpuModel: string;
  readonly cpuCount: number;
  readonly memoryMb: number;
}

export interface BenchRun {
  readonly schemaVersion: typeof SCHEMA_VERSION;
  /** The commit measured (40 lowercase hex). */
  readonly sha: string;
  readonly capturedAt: string;
  /** True only for a run on a machine that passed the clean-machine preflight (README.md). */
  readonly official: boolean;
  readonly machine: MachineProfile;
  readonly metrics: Partial<Record<MetricId, Measurement>>;
}

export class SchemaError extends Error {}

const SHA_RE = /^[0-9a-f]{40}$/;

export function median(values: readonly number[]): number {
  if (values.length === 0) throw new SchemaError("median of no samples");
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? (sorted[mid] as number) : ((sorted[mid - 1] as number) + (sorted[mid] as number)) / 2;
}

export function measurementOf(samples: readonly number[]): Measurement {
  return { value: median(samples), samples: [...samples] };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function onlyKeys(where: string, value: Record<string, unknown>, allowed: readonly string[]): void {
  for (const key of Object.keys(value)) {
    if (!allowed.includes(key)) throw new SchemaError(`${where}: unknown key ${key}`);
  }
}

function finite(where: string, value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) throw new SchemaError(`${where}: not a finite number`);
  return value;
}

function text(where: string, value: unknown): string {
  if (typeof value !== "string" || value === "") throw new SchemaError(`${where}: not a non-empty string`);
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

function parseMeasurement(id: string, value: unknown): Measurement {
  if (!isRecord(value)) throw new SchemaError(`metrics.${id}: not an object`);
  onlyKeys(`metrics.${id}`, value, ["value", "samples"]);
  const v = finite(`metrics.${id}.value`, value.value);
  if (v < 0) throw new SchemaError(`metrics.${id}.value: negative`);
  if (value.samples === undefined) return { value: v };
  if (!Array.isArray(value.samples) || value.samples.length === 0) {
    throw new SchemaError(`metrics.${id}.samples: not a non-empty array`);
  }
  const samples = value.samples.map((s, i) => finite(`metrics.${id}.samples[${i}]`, s));
  if (Math.abs(median(samples) - v) > 1e-9) throw new SchemaError(`metrics.${id}.value: not the median of its samples`);
  return { value: v, samples };
}

/** Validates parsed JSON as a schemaVersion 1 run; throws SchemaError naming the first problem. */
export function parseBenchRun(value: unknown): BenchRun {
  if (!isRecord(value)) throw new SchemaError("run: not an object");
  onlyKeys("run", value, ["schemaVersion", "sha", "capturedAt", "official", "machine", "metrics"]);
  if (value.schemaVersion !== SCHEMA_VERSION) {
    throw new SchemaError(`schemaVersion: expected ${SCHEMA_VERSION}, got ${JSON.stringify(value.schemaVersion)}`);
  }
  const sha = text("sha", value.sha);
  if (!SHA_RE.test(sha)) throw new SchemaError("sha: not 40 lowercase hex characters");
  const capturedAt = text("capturedAt", value.capturedAt);
  if (Number.isNaN(Date.parse(capturedAt))) throw new SchemaError("capturedAt: not a date");
  if (typeof value.official !== "boolean") throw new SchemaError("official: not a boolean");
  if (!isRecord(value.metrics)) throw new SchemaError("metrics: not an object");
  const metrics: Partial<Record<MetricId, Measurement>> = {};
  for (const [id, m] of Object.entries(value.metrics)) {
    if (!(id in METRICS)) throw new SchemaError(`metrics: unknown metric ${id}`);
    metrics[id as MetricId] = parseMeasurement(id, m);
  }
  return {
    schemaVersion: SCHEMA_VERSION,
    sha,
    capturedAt,
    official: value.official,
    machine: parseMachine(value.machine),
    metrics,
  };
}

export function sameMachine(a: MachineProfile, b: MachineProfile): boolean {
  return (
    a.os === b.os && a.arch === b.arch && a.cpuModel === b.cpuModel && a.cpuCount === b.cpuCount &&
    a.memoryMb === b.memoryMb
  );
}
