// Schema v2, the Part 14 gate, the robust statistics behind them, the machine registry, and the v1 compatibility
// promise: schema.ts and diff.ts read and diff a v1 run exactly as before v2 existed.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { diffRuns, formatMarkdown, readRunFile } from "./diff.ts";
import { formatAbComparison, gateRun, runGateCli } from "./gate.ts";
import { matchMachine, parseMachineRegistry, readMachineRegistry, resolveBenchMode } from "./machines.ts";
import { parseBenchRun, SchemaError } from "./schema.ts";
import { type BenchRunV2, measurementV2, METRIC_IDS_V2, METRICS_V2, type MetricIdV2, type MetricSpecV2, parseBenchRunV2, schemaVersionOf } from "./schema-v2.ts";
import { mad, median, percentile, StatsError, theilSenSlope } from "./stats.ts";

const FIXTURES = fileURLToPath(new URL("./fixtures/", import.meta.url));
const work = mkdtempSync(join(tmpdir(), "goat2-ademark-v2-test-"));
after(() => rmSync(work, { recursive: true, force: true }));

const MACHINE = { os: "darwin", osRelease: "25.1.0", arch: "arm64", cpuModel: "Apple M4", cpuCount: 10, memoryMb: 16384 };

function v2Run(metrics: Partial<Record<MetricIdV2, readonly number[]>>, over: Partial<BenchRunV2> = {}): BenchRunV2 {
  return parseBenchRunV2({
    schemaVersion: 2,
    sha: "a".repeat(40),
    capturedAt: "2026-12-12T00:00:00.000Z",
    mode: "official",
    machineId: "bench-m4",
    machine: MACHINE,
    harness: { kind: "app", scenario: "first-word", order: "single", build: null, samples: 7 },
    metrics: Object.fromEntries(Object.entries(metrics).map(([id, s]) => [id, measurementV2(s as number[])])),
    ...over,
  });
}

describe("stats", () => {
  it("median, MAD (raw, unscaled) and nearest-rank percentiles", () => {
    assert.equal(median([3, 1, 2]), 2);
    assert.equal(median([4, 1, 2, 3]), 2.5, "even counts average the two middle values, as schema.ts does");
    assert.equal(mad([1, 1, 2, 2, 4, 6, 9]), 1);
    assert.equal(mad([5, 5, 5]), 0);
    const ramp = Array.from({ length: 100 }, (_, i) => i + 1);
    assert.equal(percentile(ramp, 95), 95);
    assert.equal(percentile(ramp, 99), 99);
    assert.equal(percentile([7], 99), 7);
    assert.throws(() => median([]), /no samples/u);
    assert.throws(() => percentile([1], 0), StatsError);
    assert.throws(() => mad([1, Number.NaN]), StatsError);
  });

  it("Theil-Sen keeps a soak's slope through a garbage-collection dip and a spike", () => {
    const hourly = Array.from({ length: 13 }, (_, i) => ({ x: i / 12, y: 300 + 20 * (i / 12) }));
    assert.ok(Math.abs(theilSenSlope(hourly) - 20) < 1e-9);
    const noisy = hourly.map((p, i) => (i === 4 ? { ...p, y: p.y - 80 } : i === 9 ? { ...p, y: p.y + 200 } : p));
    assert.ok(Math.abs(theilSenSlope(noisy) - 20) < 1e-9, "two outliers out of 13 do not move the median slope");
    assert.throws(() => theilSenSlope([{ x: 1, y: 1 }, { x: 1, y: 2 }]), /two points with different x/u);
  });
});

describe("schema v1 compatibility", () => {
  it("diffs the v1 fixture byte for byte as before schema v2", () => {
    const report = diffRuns(readRunFile(join(FIXTURES, "v1-before.json")), readRunFile(join(FIXTURES, "v1-after.json")));
    assert.equal(formatMarkdown(report), readFileSync(join(FIXTURES, "v1-diff.md"), "utf8"));
    assert.deepEqual(report.breaches, ["A1_cold_start_s", "A6_idle_cpu_pct"]);
  });

  it("each schema refuses the other's files", () => {
    const v1 = JSON.parse(readFileSync(join(FIXTURES, "v1-before.json"), "utf8")) as unknown;
    assert.equal(schemaVersionOf(v1), 1);
    assert.throws(() => parseBenchRunV2(v1), /schemaVersion: expected 2/u);
    const v2 = JSON.parse(JSON.stringify(v2Run({ A1_cold_start_s: [1.2] }))) as unknown;
    assert.equal(schemaVersionOf(v2), 2);
    // The v1 parser is unchanged: it refuses the v2 file on its first unknown key.
    assert.throws(() => parseBenchRun(v2), /unknown key mode/u);
  });
});

describe("schema v2", () => {
  it("round-trips and refuses a median, a MAD or a mode that does not hold", () => {
    const run = v2Run({ A1_cold_start_s: [1.1, 1.2, 1.4] });
    assert.deepEqual(parseBenchRunV2(JSON.parse(JSON.stringify(run))), run);
    const raw = JSON.parse(JSON.stringify(run)) as { metrics: Record<string, { value: number; mad: number }>; mode: string; machineId: unknown; sha: string };
    raw.metrics.A1_cold_start_s!.value = 1.1;
    assert.throws(() => parseBenchRunV2(raw), /not the median/u);
    raw.metrics.A1_cold_start_s!.value = 1.2;
    raw.metrics.A1_cold_start_s!.mad = 0;
    assert.throws(() => parseBenchRunV2(raw), /not the MAD/u);
    assert.throws(() => v2Run({}, { machineId: null }), /official needs a registered machineId/u);
    assert.throws(() => v2Run({}, { sha: "0".repeat(40) }), /a dry run is never official/u);
    assert.throws(() => parseBenchRunV2({ ...JSON.parse(JSON.stringify(run)), metrics: { A1_cold_start_ms: { value: 1, mad: 0, samples: [1] } } }), /unknown metric/u);
    assert.throws(
      () => v2Run({}, { harness: { kind: "app", scenario: null, order: "ABAB", build: null, samples: 7 } }),
      /set exactly when order is ABAB/u,
    );
  });

  it("carries the Part 14 budgets", () => {
    const budgets = Object.fromEntries(METRIC_IDS_V2.flatMap((id) => {
      const spec: MetricSpecV2 = METRICS_V2[id];
      return spec.budgetMax === undefined ? [] : [[id, spec.budgetMax]];
    }));
    assert.deepEqual(budgets, {
      A1_cold_start_s: 1.75, A2_relaunch_s: 0.95, A3_thread_created_ms: 180, A4_first_word_ms: 350, A5_at_rest_mb: 450,
      A6_idle_cpu_pct: 0.45, A7_under_load_mb: 1450, A8_typing_lag_p95_ms: 50, C8_key_handler_p99_ms: 4, A9_ghost_weight_mb: 0,
      A10_per_thread_mb: 4.5, A11_long_thread_cold_ms: 75, A11_long_thread_cached_ms: 16, A12_soak_slope_mb_per_h: 20, B2_sidecall_tokens: 0,
    });
  });
});

describe("gate", () => {
  const budgeted = METRIC_IDS_V2.filter((id) => (METRICS_V2[id] as { readonly budgetMax?: number }).budgetMax !== undefined);

  it("passes an official run whose medians sit on their budgets, MAD aside", () => {
    const metrics = Object.fromEntries(budgeted.map((id) => {
      const max = (METRICS_V2[id] as { readonly budgetMax: number }).budgetMax;
      // Seven samples whose median is the budget and whose spread is wide: MAD never decides the gate.
      return [id, [max * 0.5, max * 0.6, max, max, max, max * 3 + 1, max * 4 + 1]];
    })) as Partial<Record<MetricIdV2, number[]>>;
    const report = gateRun(v2Run(metrics));
    assert.deepEqual(report.breaches, []);
    assert.equal(report.pass, true);
  });

  for (const id of budgeted) {
    it("fails an official run with " + id + " over its budget, and only reports it on a trend run", () => {
      const max = (METRICS_V2[id] as { readonly budgetMax: number }).budgetMax;
      const over = max === 0 ? 0.1 : max * 1.01;
      const official = gateRun(v2Run({ [id]: [over, over, over] }));
      assert.deepEqual(official.breaches, [id]);
      assert.equal(official.pass, false);
      const trend = gateRun(v2Run({ [id]: [over, over, over] }, { mode: "trend" }));
      assert.equal(trend.pass, true);
      assert.equal(trend.withinBudgets, false);
    });
  }

  it("never fails on a metric that was not measured or has no budget, and flags noise", () => {
    const report = gateRun(v2Run({ A5b_idle_renderer_private_mb: [900, 1200, 4000], A1_cold_start_s: [1, 1.2, 1.6] }));
    assert.equal(report.pass, true);
    assert.equal(report.rows.find((r) => r.id === "A4_first_word_ms")?.status, "not-measured");
    assert.equal(report.rows.find((r) => r.id === "A5b_idle_renderer_private_mb")?.status, "report");
    assert.ok(report.warnings.some((w) => w.startsWith("A1_cold_start_s is noisy")), report.warnings.join("; "));
  });

  it("a zero budget is an equality, and only A12 may be negative", () => {
    assert.deepEqual(gateRun(v2Run({ A9_ghost_weight_mb: [0, 0, 0], B2_sidecall_tokens: [0] })).breaches, []);
    assert.throws(() => v2Run({ A9_ghost_weight_mb: [-0.5, -0.5, 0] }), /A9_ghost_weight_mb\.samples: negative/u);
    assert.deepEqual(gateRun(v2Run({ A12_soak_slope_mb_per_h: [-3, -2, -1] })).breaches, [], "a shrinking soak is within budget");
  });

  it("CLI: exit 1 for an official breach, 0 for trend, 2 for a v1 file; --compare needs an ABAB pair", () => {
    const write = (name: string, run: BenchRunV2): string => {
      const path = join(work, name);
      writeFileSync(path, JSON.stringify(run));
      return path;
    };
    const quiet = () => undefined;
    assert.equal(runGateCli(["--run", write("breach.json", v2Run({ C8_key_handler_p99_ms: [4.2, 4.5, 5] }))], quiet, quiet), 1);
    assert.equal(runGateCli(["--run", write("trend.json", v2Run({ C8_key_handler_p99_ms: [4.2, 4.5, 5] }, { mode: "trend" }))], quiet, quiet), 0);
    assert.equal(runGateCli(["--run", join(FIXTURES, "v1-before.json")], quiet, quiet), 2);
    const ab = (build: "A" | "B") => v2Run({ A1_cold_start_s: [1, 1.1, 1.2] }, { harness: { kind: "app", scenario: "startup", order: "ABAB", build, samples: 3 } });
    assert.match(formatAbComparison(ab("A"), ab("B")), /\| A1_cold_start_s \| s \| 1\.1 \| 0\.1 \| 1\.1 \| 0\.1 \| 0 \| <= 1\.75 \|/u);
    assert.throws(() => formatAbComparison(ab("B"), ab("A")), /A run and the B run/u);
    let out = "";
    assert.equal(runGateCli(["--run", write("a.json", ab("A")), "--compare", write("b.json", ab("B"))], (t) => (out += t), quiet), 0);
    assert.match(out, /^ademark v2 ABAB /u);
  });

  it("run.ts --mode gate is the same CLI", () => {
    const path = join(work, "run-gate.json");
    writeFileSync(path, JSON.stringify(v2Run({ A4_first_word_ms: [400, 410, 420] })));
    const runTs = fileURLToPath(new URL("./run.ts", import.meta.url));
    assert.throws(
      () => execFileSync(process.execPath, [runTs, "--mode", "gate", "--run", path], { encoding: "utf8", stdio: "pipe" }),
      (error: { status?: number; stdout?: string }) => error.status === 1 && /A4_first_word_ms \| ms \| 410 .*\| breach \|/u.test(error.stdout ?? ""),
    );
  });
});

describe("machines.json", () => {
  it("the shipped registry parses; matching uses the hardware profile, never the OS release", () => {
    const registry = readMachineRegistry();
    assert.ok(registry.machines.length > 0);
    const first = registry.machines[0]!;
    assert.equal(matchMachine(registry, { ...first.match, osRelease: "anything" })?.id, first.id);
    assert.equal(matchMachine(registry, { ...first.match, osRelease: "x", memoryMb: first.match.memoryMb + 1 }), null);
  });

  it("refuses duplicates, unknown keys and unknown modes; official needs an official machine", () => {
    const machine = { id: "bench-m4", mode: "official", match: { os: "darwin", arch: "arm64", cpuModel: "Apple M4", cpuCount: 10, memoryMb: 16384 }, notes: "" };
    const registry = parseMachineRegistry({ schemaVersion: 1, machines: [machine, { ...machine, id: "trend-x", mode: "trend", match: { ...machine.match, cpuCount: 8 } }] });
    assert.throws(() => parseMachineRegistry({ schemaVersion: 1, machines: [machine, machine] }), /listed twice/u);
    assert.throws(() => parseMachineRegistry({ schemaVersion: 1, machines: [{ ...machine, id: "other" }, machine] }), /same profile/u);
    assert.throws(() => parseMachineRegistry({ schemaVersion: 1, machines: [{ ...machine, host: "x" }] }), /unknown key host/u);
    assert.throws(() => parseMachineRegistry({ schemaVersion: 1, machines: [{ ...machine, mode: "release" }] }), /trend or official/u);
    assert.equal(resolveBenchMode(registry.machines[0]!, true), "official");
    assert.equal(resolveBenchMode(registry.machines[0]!, false), "trend");
    assert.throws(() => resolveBenchMode(registry.machines[1]!, true), /lists trend-x as a trend machine/u);
    assert.throws(() => resolveBenchMode(null, true), /not in scripts\/bench\/ademark\/machines\.json/u);
  });
});

describe("SchemaError", () => {
  it("is the error both schemas throw", () => {
    assert.throws(() => parseBenchRunV2(null), SchemaError);
  });
});

