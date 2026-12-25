// Tests for scripts/bench-phone-use.ts, without a phone: the printed cell runs against a fake one.
// crates/goat2-screen-cell/src/protocol/phone_surface_tests.rs runs the same cell through the real cell engine.
//   node --test scripts/bench-phone-use.test.ts
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import {
  CELL_CALLS_MAX,
  callsOf,
  cellSource,
  formatCompare,
  formatReport,
  main,
  mockPhone,
  parseArgs,
  parseSamples,
  percentile,
  reportOf,
  runCell,
  type Samples,
  stepsOf,
  UsageError,
} from "./bench-phone-use.ts";

const INPUT = ["--mock", "--input", "--app", "com.example.app"];

async function output(...argv: string[]): Promise<string> {
  let text = "";
  await main(argv, (part) => {
    text += part;
  });
  return text;
}

function coded(code: unknown): Error {
  return Object.assign(new Error("private screen text"), { code });
}

test("one seed gives one report, another seed gives other times", async () => {
  const first = await output("--mock", "--json");
  assert.equal(await output("--mock", "--json"), first);
  assert.notEqual(await output("--mock", "--json", "--seed", "2"), first);
});

test("a run without --input only reads", async () => {
  const phone = mockPhone(1);
  const run = await runCell(cellSource(parseArgs(["--mock"]), "mock"), phone);
  assert.deepEqual([...new Set(phone.calls)], ["describe", "observe"]);
  assert.equal(run.samples.length, 5 * 3, "warmup rounds are not reported");
  assert.equal(phone.calls.length, 6 * 3);
});

test("an input run claims control, releases it at the end and stays within the calls it announced", async () => {
  const options = parseArgs(INPUT);
  const phone = mockPhone(1);
  await runCell(cellSource(options, "mock"), phone);
  assert.equal(phone.calls[0], "claimControl");
  assert.equal(phone.calls.at(-1), "releaseControl");
  assert.equal(phone.calls.length + 1, callsOf(options), "plus the binding");
  assert.ok(callsOf(options) <= CELL_CALLS_MAX);
});

test("failures are counted by code, keep their times out and never carry a message", async () => {
  const phone = mockPhone(1, (method, call) => {
    if (method === "describe") return { verdict: "unverifiable" };
    if (call % 3 === 2) return coded("not_ready");
    return { verdict: "confirmed" };
  });
  const run = await runCell(cellSource(parseArgs(["--mock"]), "mock"), phone);
  const report = reportOf([run]);
  assert.deepEqual(report.steps["observe"]?.failures, { not_ready: 5 });
  assert.equal(report.steps["observe"]?.p50, null);
  assert.equal(report.steps["describe"]?.unconfirmed, 5);
  assert.equal(report.stepsPerSecond, Math.round((10 / run.wallMs) * 100_000) / 100, "failed steps do not count");
  assert.ok(!JSON.stringify(run).includes("private"));
});

test("a refused or ineffective reply is a failure, and an odd code is not passed on", async () => {
  for (const [reply, code] of [
    [{ ok: false, code: "app_not_found" }, "app_not_found"],
    [{ verdict: "suspected_noop" }, "error"],
    [coded("Alice <alice@example.com>"), "error"],
  ] as const) {
    const run = await runCell(cellSource(parseArgs(["--mock"]), "mock"), mockPhone(1, (method) => (method === "describe" ? reply : {})));
    assert.deepEqual(reportOf([run]).steps["describe"]?.failures, { [code]: 5 });
  }
});

test("three failures in a row end the run, release control and mark the report", async () => {
  const phone = mockPhone(1, (method) => (method.endsWith("Control") ? {} : coded("curtain_active")));
  const run = await runCell(cellSource(parseArgs([...INPUT, "--warmup", "0"]), "mock"), phone);
  assert.equal(run.stopped, "failures");
  assert.equal(run.samples.length, 3);
  assert.equal(phone.calls.at(-1), "releaseControl");
  assert.match(formatReport(reportOf([run])), /INCOMPLETE/);
});

test("a slow phone ends the run at its time budget", async () => {
  const phone = mockPhone(1);
  let extra = 0;
  const now = phone.clock.now;
  phone.clock.now = () => now() + (extra += 5_000);
  const run = await runCell(cellSource(parseArgs(["--mock"]), "mock"), phone);
  assert.equal(run.stopped, "budget");
});

test("percentiles are measured values", () => {
  const times = [1, 2, 3, 4, 5, 6, 7, 8, 9, 100];
  assert.deepEqual([0, 0.5, 0.95, 1].map((q) => percentile(times, q)), [1, 5, 100, 100]);
  assert.equal(percentile([], 0.5), null);
});

test("cells with the same settings are added up, others are refused", async () => {
  const run = (...argv: string[]) => runCell(cellSource(parseArgs(argv), "mock"), mockPhone(1));
  const one = await run("--mock");
  const both = reportOf([one, one]);
  assert.equal(both.steps["observe"]?.n, 10);
  assert.equal(both.stepsPerSecond, reportOf([one]).stepsPerSecond);
  const other = await run("--mock", "--iterations", "3");
  assert.throws(() => reportOf([one, other]), UsageError);
  assert.throws(() => reportOf([one, { ...one, source: "phone" } as Samples]), UsageError);
  assert.throws(() => formatCompare(reportOf([one]), reportOf([other])), UsageError);
});

test("the printed cell is for a phone, and a report names no device", async () => {
  const cell = await output("--cell", "--device", "SERIAL-1");
  assert.match(cell, /"cellWallMs": 120000/);
  assert.match(cell, /"deviceId":"SERIAL-1"/);
  const run = await runCell(cell, mockPhone(1));
  assert.equal(run.source, "phone");
  assert.ok(!JSON.stringify(reportOf([run])).includes("SERIAL-1"));
});

test("saved samples give a report, a file and a comparison", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "phone-bench-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const [samples, report] = [path.join(dir, "samples.json"), path.join(dir, "report.json")];
  fs.writeFileSync(samples, JSON.stringify(await runCell(await output("--cell"), mockPhone(1))));
  assert.match(await output("--samples", samples, "--out", report), /Real phone/);
  assert.match(await output("--samples", samples, "--compare", report), /\+0\.0%/);
  await assert.rejects(output("--samples", report), /not the JSON a benchmark cell returned/);
  await assert.rejects(output("--samples", samples, "--compare", samples), /is not a goat2\.phone-bench\/1 report/);
});

test("damaged samples are refused", async () => {
  const good = await runCell(cellSource(parseArgs(["--mock"]), "mock"), mockPhone(1));
  const first = good.samples[0];
  for (const bad of [null, {}, { ...good, wallMs: -1 }, { ...good, config: undefined }, { ...good, samples: [{ ...first, ms: "4" }] }, { ...good, samples: [{ ...first, step: "other" }] }])
    assert.throws(() => parseSamples(bad, "x"), UsageError);
});

test("arguments that cannot work are refused before anything runs", () => {
  for (const argv of [
    [],
    ["--mock", "--cell"],
    ["--mock", "--iterations", "0"],
    ["--mock", "--iterations", "1.5"],
    ["--mock", "--iterations", "30"],
    ["--cell", "--input"],
    ["--cell", "--app", "com.example.app"],
    ["--cell", "--out", "x.json"],
    ["--mock", "--seed"],
    ["--unknown"],
  ])
    assert.throws(() => parseArgs(argv), UsageError, argv.join(" "));
  assert.equal(stepsOf(parseArgs(INPUT)).length, 8);
});
