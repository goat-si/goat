import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, test } from "node:test";

import { diffRuns, formatMarkdown, runDiffCli } from "./diff.ts";
import { type BenchRun, DRY_RUN_SHA, measurementOf, type MetricId, parseBenchRun, SchemaError } from "./schema.ts";

const BEFORE_SHA = "1111111111111111111111111111111111111111";
const AFTER_SHA = "2222222222222222222222222222222222222222";
const MACHINE = { os: "darwin", osRelease: "25.0.0", arch: "arm64", cpuModel: "Test CPU", cpuCount: 8, memoryMb: 16384 };
const scratch = mkdtempSync(join(tmpdir(), "goat2-ademark-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

function run(sha: string, metrics: Partial<Record<MetricId, number>>, machine = MACHINE): BenchRun {
  return parseBenchRun({
    schemaVersion: 1,
    sha,
    capturedAt: "2026-12-09T00:00:00Z",
    official: true,
    machine,
    metrics: Object.fromEntries(Object.entries(metrics).map(([id, value]) => [id, { value }])),
  });
}

function statusOf(before: Partial<Record<MetricId, number>>, afterRun: Partial<Record<MetricId, number>>, id: MetricId) {
  return diffRuns(run(BEFORE_SHA, before), run(AFTER_SHA, afterRun)).rows.find((r) => r.id === id)?.status;
}

describe("dry runs", () => {
  const real = run(BEFORE_SHA, { A1_cold_start_s: 2, H2_host_ready_ms: 40 });
  const dry = run(DRY_RUN_SHA, { H2_host_ready_ms: 50 });
  test("a dry run is never compared with a real run, on either side and whatever the flags", () => {
    assert.throws(() => diffRuns(dry, run(AFTER_SHA, { A1_cold_start_s: 9 }), { allowDryRun: true }), /before is a --dry-run/);
    assert.throws(() => diffRuns(real, dry, { allowDryRun: true }), /after is a --dry-run/);
  });
  test("two dry runs compare only as an explicit harness check", () => {
    assert.throws(() => diffRuns(dry, dry), /--allow-dry-run/);
    const report = diffRuns(dry, dry, { allowDryRun: true });
    assert.equal(report.pass, true);
    assert.ok(report.warnings.some((w) => /checks the harness/.test(w)));
  });
});

describe("schema", () => {
  const valid = {
    schemaVersion: 1, sha: BEFORE_SHA, capturedAt: "2026-12-09T00:00:00Z", official: false, machine: MACHINE,
    metrics: { H2_host_ready_ms: { value: 20, samples: [30, 10, 20] } },
  };
  test("accepts a valid run and keeps its samples", () => {
    assert.deepEqual(parseBenchRun(valid).metrics.H2_host_ready_ms, { value: 20, samples: [30, 10, 20] });
    assert.deepEqual(measurementOf([4, 1, 3, 2]), { value: 2.5, samples: [4, 1, 3, 2] });
  });
  test("refuses unknown keys, unknown metrics, other schema versions, short SHAs and fudged medians", () => {
    assert.throws(() => parseBenchRun({ ...valid, hostname: "x" }), /unknown key hostname/);
    assert.throws(() => parseBenchRun({ ...valid, machine: { ...MACHINE, user: "x" } }), /machine: unknown key user/);
    assert.throws(() => parseBenchRun({ ...valid, metrics: { A3_bogus: { value: 1 } } }), /unknown metric A3_bogus/);
    assert.throws(() => parseBenchRun({ ...valid, schemaVersion: 2 }), /schemaVersion: expected 1/);
    assert.throws(() => parseBenchRun({ ...valid, sha: "abc123" }), /40 lowercase hex/);
    assert.throws(() => parseBenchRun({ ...valid, metrics: { A1_cold_start_s: { value: 1, samples: [2, 3] } } }), /not the median/);
    assert.throws(() => parseBenchRun({ ...valid, metrics: { A1_cold_start_s: { value: Number.NaN } } }), /not a finite number/);
    assert.throws(() => parseBenchRun({ ...valid, metrics: { A1_cold_start_s: { value: -1 } } }), /negative/);
  });
});

describe("gates", () => {
  test("A1 cold start fails above +5%", () => {
    assert.equal(statusOf({ A1_cold_start_s: 2 }, { A1_cold_start_s: 2.1 }, "A1_cold_start_s"), "pass");
    assert.equal(statusOf({ A1_cold_start_s: 2 }, { A1_cold_start_s: 2.11 }, "A1_cold_start_s"), "regression");
    assert.equal(statusOf({ A1_cold_start_s: 2 }, { A1_cold_start_s: 1.5 }, "A1_cold_start_s"), "pass");
  });
  test("A5 at rest fails above +30 MB", () => {
    assert.equal(statusOf({ A5_at_rest_mb: 400 }, { A5_at_rest_mb: 430 }, "A5_at_rest_mb"), "pass");
    assert.equal(statusOf({ A5_at_rest_mb: 400 }, { A5_at_rest_mb: 430.5 }, "A5_at_rest_mb"), "regression");
  });
  test("A6 idle CPU fails above +0.15 percentage points, float noise aside", () => {
    assert.equal(statusOf({ A6_idle_cpu_pct: 1 }, { A6_idle_cpu_pct: 1.15 }, "A6_idle_cpu_pct"), "pass");
    assert.equal(statusOf({ A6_idle_cpu_pct: 0.1 }, { A6_idle_cpu_pct: 0.25 }, "A6_idle_cpu_pct"), "pass");
    assert.equal(statusOf({ A6_idle_cpu_pct: 1 }, { A6_idle_cpu_pct: 1.16 }, "A6_idle_cpu_pct"), "regression");
  });
  test("side-call tokens and ghost weight have a budget of zero, with or without a baseline", () => {
    assert.equal(statusOf({}, { B1_sidecall_tokens: 0 }, "B1_sidecall_tokens"), "pass");
    assert.equal(statusOf({}, { B1_sidecall_tokens: 1 }, "B1_sidecall_tokens"), "over-budget");
    assert.equal(statusOf({ A9_ghost_weight_mb: 5 }, { A9_ghost_weight_mb: 2 }, "A9_ghost_weight_mb"), "over-budget");
    assert.equal(statusOf({ A9_ghost_weight_mb: 0 }, { A9_ghost_weight_mb: 0 }, "A9_ghost_weight_mb"), "pass");
  });
  test("a gated metric measured before but not after is missing and fails", () => {
    const report = diffRuns(run(BEFORE_SHA, { A1_cold_start_s: 2 }), run(AFTER_SHA, {}));
    assert.equal(report.rows.find((r) => r.id === "A1_cold_start_s")?.status, "missing");
    assert.equal(report.pass, false);
    assert.deepEqual(report.breaches, ["A1_cold_start_s"]);
  });
  test("report-only metrics never fail", () => {
    const report = diffRuns(run(BEFORE_SHA, { A7_under_load_mb: 100 }), run(AFTER_SHA, { A7_under_load_mb: 900, H2_host_ready_ms: 50 }));
    assert.equal(report.pass, true);
    assert.equal(report.rows.find((r) => r.id === "A7_under_load_mb")?.status, "info");
    assert.equal(report.rows.find((r) => r.id === "H2_host_ready_ms")?.status, "new");
    assert.equal(report.rows.find((r) => r.id === "A2_relaunch_s")?.status, "not-measured");
  });
});

describe("report", () => {
  test("refuses runs from two machines unless asked, and then warns", () => {
    const other = { ...MACHINE, cpuModel: "Other CPU" };
    assert.throws(() => diffRuns(run(BEFORE_SHA, {}), run(AFTER_SHA, {}, other)), SchemaError);
    const report = diffRuns(run(BEFORE_SHA, {}), run(AFTER_SHA, {}, other), { allowCrossMachine: true });
    assert.match(report.warnings.join("\n"), /different machines/);
  });
  test("the Markdown table lists every metric in schema order with deltas", () => {
    const md = formatMarkdown(diffRuns(run(BEFORE_SHA, { A1_cold_start_s: 2 }), run(AFTER_SHA, { A1_cold_start_s: 2.5 })));
    assert.match(md, /^ademark 111111111111 -> 222222222222: FAIL \(A1_cold_start_s\)/);
    assert.match(md, /\| A1_cold_start_s \| s \| 2 \| 2\.5 \| \+0\.5 \| \+25% \| <= \+5% \| regression \|/);
    const rows = md.split("\n").filter((l) => /^\| [A-Z]/.test(l)).map((l) => l.split(" | ")[0]);
    assert.equal(rows[0], "| A1_cold_start_s");
    assert.equal(rows.at(-1), "| H4_host_children");
  });
  test("the CLI exits 0 on pass, 1 on a breach and 2 on invalid input, and writes the JSON report", () => {
    const write = (name: string, value: unknown) => {
      const file = join(scratch, name);
      writeFileSync(file, JSON.stringify(value));
      return file;
    };
    const base = write("base.json", run(BEFORE_SHA, { A5_at_rest_mb: 400 }));
    const good = write("good.json", run(AFTER_SHA, { A5_at_rest_mb: 410 }));
    const bad = write("bad.json", run(AFTER_SHA, { A5_at_rest_mb: 500 }));
    const broken = write("broken.json", { schemaVersion: 1 });
    const out: string[] = [];
    const err: string[] = [];
    const jsonOut = join(scratch, "report.json");
    assert.equal(runDiffCli(["--before", base, "--after", good, "--json", jsonOut], (t) => out.push(t), (t) => err.push(t)), 0);
    assert.equal((JSON.parse(readFileSync(jsonOut, "utf8")) as { pass: boolean }).pass, true);
    assert.equal(runDiffCli(["--before", base, "--after", bad], (t) => out.push(t), (t) => err.push(t)), 1);
    assert.match(out.at(-1) ?? "", /FAIL \(A5_at_rest_mb\)/);
    assert.equal(runDiffCli(["--before", base, "--after", broken], (t) => out.push(t), (t) => err.push(t)), 2);
    assert.match(err.at(-1) ?? "", /broken\.json: sha: not a non-empty string/);
    assert.equal(runDiffCli(["--before", base], (t) => out.push(t), (t) => err.push(t)), 2);
  });
});
