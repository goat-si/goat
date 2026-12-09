#!/usr/bin/env node
// Compares two ademark runs (schema.ts) of one machine: a before SHA and an after SHA. Prints a Markdown table,
// optionally writes the JSON report, and exits 1 when a gate or budget is breached (A1 +5%, A5 +30 MB,
// A6 +0.15 percentage points, B1_sidecall_tokens > 0, A9 > 0), 2 when an input is invalid.
//
//   node scripts/bench/ademark/diff.ts --before base.json --after head.json [--json report.json]
//     [--markdown report.md] [--allow-cross-machine]
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

import {
  type BenchRun,
  DRY_RUN_SHA,
  METRIC_IDS,
  METRICS,
  type MetricId,
  type MetricSpec,
  type MetricUnit,
  parseBenchRun,
  SCHEMA_VERSION,
  SchemaError,
  sameMachine,
} from "./schema.ts";

/**
 * pass: a gated metric within its gate. regression: over its gate. over-budget: over its absolute budget.
 * missing: gated in the baseline but not measured after, so no claim is possible. new: measured after only.
 * info: reported, no gate. not-measured: in neither run.
 */
export type RowStatus = "pass" | "regression" | "over-budget" | "missing" | "new" | "info" | "not-measured";

export interface DiffRow {
  readonly id: MetricId;
  readonly unit: MetricUnit;
  readonly before: number | null;
  readonly after: number | null;
  readonly delta: number | null;
  readonly deltaPct: number | null;
  readonly status: RowStatus;
  /** The rule the row was judged by, e.g. "<= +5%" or "<= 0". */
  readonly rule: string;
}

export interface DiffReport {
  readonly schemaVersion: typeof SCHEMA_VERSION;
  readonly before: { readonly sha: string; readonly capturedAt: string; readonly official: boolean };
  readonly after: { readonly sha: string; readonly capturedAt: string; readonly official: boolean };
  readonly pass: boolean;
  readonly breaches: readonly MetricId[];
  readonly warnings: readonly string[];
  readonly rows: readonly DiffRow[];
}

export interface DiffOptions {
  readonly allowCrossMachine?: boolean;
  /** Both runs are --dry-run output and the diff only checks the harness (never allowed for one dry run). */
  readonly allowDryRun?: boolean;
}

/** Float noise in the inputs never decides a gate. */
const EPSILON = 1e-9;
const FAILING: ReadonlySet<RowStatus> = new Set(["regression", "over-budget", "missing"]);

function ruleText(spec: MetricSpec): string {
  const parts: string[] = [];
  if (spec.gate?.kind === "relative") parts.push(`<= +${spec.gate.maxPct}%`);
  if (spec.gate?.kind === "absolute") parts.push(`<= +${spec.gate.maxDelta} ${spec.unit}`);
  if (spec.budgetMax !== undefined) parts.push(`<= ${spec.budgetMax}`);
  return parts.length > 0 ? parts.join(", ") : "report";
}

export function judgeMetric(spec: MetricSpec, before: number | null, after: number | null): RowStatus {
  const gated = spec.gate !== undefined || spec.budgetMax !== undefined;
  if (after === null) {
    if (before === null) return "not-measured";
    return gated ? "missing" : "info";
  }
  if (spec.budgetMax !== undefined && after > spec.budgetMax + EPSILON) return "over-budget";
  if (spec.gate !== undefined && before !== null) {
    const limit = spec.gate.kind === "relative" ? before * (1 + spec.gate.maxPct / 100) : before + spec.gate.maxDelta;
    if (after > limit + EPSILON) return "regression";
    return "pass";
  }
  if (spec.budgetMax !== undefined) return "pass";
  return before === null ? "new" : "info";
}

export function diffRuns(before: BenchRun, after: BenchRun, options: DiffOptions = {}): DiffReport {
  const warnings: string[] = [];
  // A dry run describes fake-host.ts and has no A or B metrics: as a baseline every gated metric would read as
  // new (a pass), and as the after side it would compare GOAT with a stand-in. Refused, unless both are dry runs
  // and the caller says this is a harness check.
  const dry = [before, after].filter((r) => r.sha === DRY_RUN_SHA).length;
  if (dry === 1) {
    throw new SchemaError(`${before.sha === DRY_RUN_SHA ? "before" : "after"} is a --dry-run of fake-host.ts, not a measurement of GOAT: it cannot be compared with a real run`);
  }
  if (dry === 2) {
    if (options.allowDryRun !== true) {
      throw new SchemaError("both runs are --dry-run output of fake-host.ts, not a baseline (pass --allow-dry-run to check the harness)");
    }
    warnings.push("both runs are dry runs of fake-host.ts: this checks the harness and says nothing about GOAT");
  }
  if (!sameMachine(before.machine, after.machine)) {
    if (options.allowCrossMachine !== true) {
      throw new SchemaError("before and after ran on different machines (pass --allow-cross-machine to compare anyway)");
    }
    warnings.push("before and after ran on different machines: deltas mix hardware with code");
  }
  if (before.machine.osRelease !== after.machine.osRelease) warnings.push("the OS release changed between runs");
  if (!before.official || !after.official) warnings.push("at least one run is not official (clean-machine preflight not passed)");
  if (before.sha === after.sha) warnings.push("before and after measure the same commit: this is a noise check");
  const rows: DiffRow[] = METRIC_IDS.map((id) => {
    const spec: MetricSpec = METRICS[id];
    const b = before.metrics[id]?.value ?? null;
    const a = after.metrics[id]?.value ?? null;
    const delta = a !== null && b !== null ? a - b : null;
    const deltaPct = delta !== null && b !== null && b !== 0 ? (delta / b) * 100 : null;
    return { id, unit: spec.unit, before: b, after: a, delta, deltaPct, status: judgeMetric(spec, b, a), rule: ruleText(spec) };
  });
  const breaches = rows.filter((r) => FAILING.has(r.status)).map((r) => r.id);
  return {
    schemaVersion: SCHEMA_VERSION,
    before: { sha: before.sha, capturedAt: before.capturedAt, official: before.official },
    after: { sha: after.sha, capturedAt: after.capturedAt, official: after.official },
    pass: breaches.length === 0,
    breaches,
    warnings,
    rows,
  };
}

function num(value: number | null, signed = false): string {
  if (value === null) return "-";
  const rounded = Math.round(value * 1000) / 1000;
  return signed && rounded > 0 ? `+${rounded}` : String(rounded);
}

export function formatMarkdown(report: DiffReport): string {
  const lines = [
    `ademark ${report.before.sha.slice(0, 12)} -> ${report.after.sha.slice(0, 12)}: ${report.pass ? "PASS" : `FAIL (${report.breaches.join(", ")})`}`,
    "",
    "| metric | unit | before | after | delta | delta % | rule | status |",
    "|---|---|---:|---:|---:|---:|---|---|",
    ...report.rows.map(
      (r) =>
        `| ${r.id} | ${r.unit} | ${num(r.before)} | ${num(r.after)} | ${num(r.delta, true)} | ${r.deltaPct === null ? "-" : `${num(r.deltaPct, true)}%`} | ${r.rule} | ${r.status} |`,
    ),
  ];
  if (report.warnings.length > 0) lines.push("", ...report.warnings.map((w) => `- warning: ${w}`));
  return `${lines.join("\n")}\n`;
}

export function readRunFile(path: string): BenchRun {
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    throw new SchemaError(`${path}: ${error instanceof Error ? error.message : String(error)}`);
  }
  try {
    return parseBenchRun(parsed);
  } catch (error) {
    throw new SchemaError(`${path}: ${error instanceof Error ? error.message : String(error)}`);
  }
}

/** The CLI; returns the exit code (0 pass, 1 breach, 2 invalid input). */
export function runDiffCli(argv: readonly string[], out: (text: string) => void, err: (text: string) => void): number {
  const values = new Map<string, string>();
  let allowCrossMachine = false;
  let allowDryRun = false;
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i] ?? "";
    if (flag === "--allow-cross-machine") {
      allowCrossMachine = true;
      continue;
    }
    if (flag === "--allow-dry-run") {
      allowDryRun = true;
      continue;
    }
    if (!["--before", "--after", "--json", "--markdown"].includes(flag)) {
      err(`diff: unknown option ${flag}\n`);
      return 2;
    }
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) {
      err(`diff: ${flag} needs a value\n`);
      return 2;
    }
    values.set(flag, value);
    i += 1;
  }
  const beforePath = values.get("--before");
  const afterPath = values.get("--after");
  if (beforePath === undefined || afterPath === undefined) {
    err("diff: --before and --after are required\n");
    return 2;
  }
  let report: DiffReport;
  try {
    report = diffRuns(readRunFile(beforePath), readRunFile(afterPath), { allowCrossMachine, allowDryRun });
  } catch (error) {
    if (!(error instanceof SchemaError)) throw error;
    err(`diff: ${error.message}\n`);
    return 2;
  }
  const markdown = formatMarkdown(report);
  const jsonPath = values.get("--json");
  if (jsonPath !== undefined) writeFileSync(jsonPath, `${JSON.stringify(report, null, 2)}\n`);
  const mdPath = values.get("--markdown");
  if (mdPath !== undefined) writeFileSync(mdPath, markdown);
  out(markdown);
  return report.pass ? 0 : 1;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  process.exitCode = runDiffCli(
    process.argv.slice(2),
    (t) => process.stdout.write(t),
    (t) => process.stderr.write(t),
  );
}
