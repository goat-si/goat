#!/usr/bin/env node
// Judges one ademark schema v2 run (schema-v2.ts) against the Part 14 budgets. A breach fails an official run (exit 1)
// and is reported as a warning on a trend run (exit 0): trend machines are not clean enough to hold a release to a
// budget, but their numbers still show the direction. A metric with no budget, or not measured, never fails. MAD is
// shown next to each median and flags a noisy metric; it never decides the gate.
//
//   node scripts/bench/ademark/gate.ts --run run.json [--json report.json] [--markdown report.md]
//   node scripts/bench/ademark/gate.ts --run a.json --compare b.json      (ABAB pair: A vs B table, then each gate)
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

import { SchemaError } from "./schema.ts";
import { type BenchRunV2, METRIC_IDS_V2, METRICS_V2, type MetricIdV2, type MetricSpecV2, parseBenchRunV2 } from "./schema-v2.ts";

/** pass: within budget. breach: over budget. report: measured, no budget. not-measured: absent from the run. */
export type GateStatus = "pass" | "breach" | "report" | "not-measured";

export interface GateRow {
  readonly id: MetricIdV2;
  readonly unit: string;
  readonly value: number | null;
  readonly mad: number | null;
  readonly samples: number;
  readonly budgetMax: number | null;
  readonly status: GateStatus;
}

export interface GateReport {
  readonly sha: string;
  readonly mode: BenchRunV2["mode"];
  readonly machineId: string | null;
  /** No budget breached. */
  readonly withinBudgets: boolean;
  /** The exit decision: official runs fail on a breach, trend runs never do. */
  readonly pass: boolean;
  readonly breaches: readonly MetricIdV2[];
  readonly warnings: readonly string[];
  readonly rows: readonly GateRow[];
}

/** Float noise never decides a budget. */
const EPSILON = 1e-9;
/** A metric whose MAD is above this share of its median is called noisy in the report. */
export const NOISY_MAD_SHARE = 0.1;

export function judgeBudget(spec: MetricSpecV2, value: number | null): GateStatus {
  if (value === null) return "not-measured";
  if (spec.budgetMax === undefined) return "report";
  // A zero budget means "== 0" (A9 ghost weight, B2 side-call tokens): anything else breaches it.
  if (spec.budgetMax === 0) return Math.abs(value) > EPSILON ? "breach" : "pass";
  return value > spec.budgetMax + EPSILON ? "breach" : "pass";
}

export function gateRun(run: BenchRunV2): GateReport {
  const warnings: string[] = [];
  if (run.mode === "trend") warnings.push("trend run: budgets are reported, not enforced (machines.json mode trend, or an unregistered machine)");
  if (run.machineId === null) warnings.push("this machine is not in machines.json");
  const rows: GateRow[] = METRIC_IDS_V2.map((id) => {
    const spec: MetricSpecV2 = METRICS_V2[id];
    const m = run.metrics[id];
    const status = judgeBudget(spec, m?.value ?? null);
    if (m !== undefined && m.value > 0 && m.mad / m.value > NOISY_MAD_SHARE) {
      warnings.push(id + " is noisy: MAD " + round(m.mad) + " is " + Math.round((m.mad / m.value) * 100) + "% of the median");
    }
    return { id, unit: spec.unit, value: m?.value ?? null, mad: m?.mad ?? null, samples: m?.samples.length ?? 0, budgetMax: spec.budgetMax ?? null, status };
  });
  const breaches = rows.filter((r) => r.status === "breach").map((r) => r.id);
  return {
    sha: run.sha,
    mode: run.mode,
    machineId: run.machineId,
    withinBudgets: breaches.length === 0,
    pass: breaches.length === 0 || run.mode === "trend",
    breaches,
    warnings,
    rows,
  };
}

function round(value: number): number {
  return Math.round(value * 1000) / 1000;
}

const num = (value: number | null): string => (value === null ? "-" : String(round(value)));

export function formatGateMarkdown(report: GateReport): string {
  const verdict = report.withinBudgets ? "PASS" : report.pass ? "BREACH (trend, not enforced: " + report.breaches.join(", ") + ")" : "FAIL (" + report.breaches.join(", ") + ")";
  const lines = [
    "ademark v2 " + report.sha.slice(0, 12) + " (" + report.mode + ", machine " + (report.machineId ?? "unregistered") + "): " + verdict,
    "",
    "| metric | unit | median | MAD | n | budget | status |",
    "|---|---|---:|---:|---:|---:|---|",
    ...report.rows
      .filter((r) => r.status !== "not-measured")
      .map((r) => "| " + r.id + " | " + r.unit + " | " + num(r.value) + " | " + num(r.mad) + " | " + r.samples + " | " + (r.budgetMax === null ? "-" : "<= " + r.budgetMax) + " | " + r.status + " |"),
  ];
  const unmeasured = report.rows.filter((r) => r.status === "not-measured" && r.budgetMax !== null).map((r) => r.id);
  if (unmeasured.length > 0) lines.push("", "not measured in this run (budgeted): " + unmeasured.join(", "));
  if (report.warnings.length > 0) lines.push("", ...report.warnings.map((w) => "- warning: " + w));
  return lines.join("\n") + "\n";
}

/** A vs B medians of an ABAB pair (same machine, same scenario, same sample count). */
export function formatAbComparison(a: BenchRunV2, b: BenchRunV2): string {
  if (a.harness.order !== "ABAB" || b.harness.order !== "ABAB" || a.harness.build !== "A" || b.harness.build !== "B") {
    throw new SchemaError("--compare needs the A run and the B run of one ABAB capture");
  }
  if (a.harness.samples !== b.harness.samples || a.harness.scenario !== b.harness.scenario) {
    throw new SchemaError("--compare: the two runs took different scenarios or sample counts");
  }
  const lines = [
    "ademark v2 ABAB " + a.sha.slice(0, 12) + " (A) vs " + b.sha.slice(0, 12) + " (B), " + a.harness.samples + " samples each",
    "",
    "| metric | unit | A median | A MAD | B median | B MAD | delta | budget |",
    "|---|---|---:|---:|---:|---:|---:|---:|",
  ];
  for (const id of METRIC_IDS_V2) {
    const ma = a.metrics[id];
    const mb = b.metrics[id];
    if (ma === undefined && mb === undefined) continue;
    const spec: MetricSpecV2 = METRICS_V2[id];
    const delta = ma !== undefined && mb !== undefined ? mb.value - ma.value : null;
    lines.push(
      "| " + id + " | " + spec.unit + " | " + num(ma?.value ?? null) + " | " + num(ma?.mad ?? null) + " | " + num(mb?.value ?? null) + " | " +
        num(mb?.mad ?? null) + " | " + (delta === null ? "-" : (delta > 0 ? "+" : "") + round(delta)) + " | " + (spec.budgetMax === undefined ? "-" : "<= " + spec.budgetMax) + " |",
    );
  }
  return lines.join("\n") + "\n";
}

export function readRunV2(path: string): BenchRunV2 {
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    throw new SchemaError(path + ": " + (error instanceof Error ? error.message : String(error)));
  }
  try {
    return parseBenchRunV2(parsed);
  } catch (error) {
    throw new SchemaError(path + ": " + (error instanceof Error ? error.message : String(error)));
  }
}

/** The CLI; returns the exit code (0 pass, 1 an official run over a budget, 2 invalid input). */
export function runGateCli(argv: readonly string[], out: (text: string) => void, err: (text: string) => void): number {
  const values = new Map<string, string>();
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i] ?? "";
    if (!["--run", "--compare", "--json", "--markdown"].includes(flag)) {
      err("gate: unknown option " + flag + "\n");
      return 2;
    }
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) {
      err("gate: " + flag + " needs a value\n");
      return 2;
    }
    values.set(flag, value);
    i += 1;
  }
  const runPath = values.get("--run");
  if (runPath === undefined) {
    err("gate: --run is required\n");
    return 2;
  }
  let reports: GateReport[];
  let text = "";
  try {
    const run = readRunV2(runPath);
    const comparePath = values.get("--compare");
    const runs = [run];
    if (comparePath !== undefined) {
      const other = readRunV2(comparePath);
      text += formatAbComparison(run, other) + "\n";
      runs.push(other);
    }
    reports = runs.map(gateRun);
  } catch (error) {
    if (!(error instanceof SchemaError)) throw error;
    err("gate: " + error.message + "\n");
    return 2;
  }
  text += reports.map(formatGateMarkdown).join("\n");
  const jsonPath = values.get("--json");
  if (jsonPath !== undefined) writeFileSync(jsonPath, JSON.stringify(reports.length === 1 ? reports[0] : reports, null, 2) + "\n");
  const mdPath = values.get("--markdown");
  if (mdPath !== undefined) writeFileSync(mdPath, text);
  out(text);
  return reports.every((r) => r.pass) ? 0 : 1;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  process.exitCode = runGateCli(process.argv.slice(2), (t) => process.stdout.write(t), (t) => process.stderr.write(t));
}

