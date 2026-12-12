// RED-first cases for the wire-budget runner and ratchet (scripts/metrics/wire/lib.ts): each check fails on a
// synthetic bloat or loosening and passes on clean input, and the checked-in budgets file is well formed.
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { type Budget, type BudgetsFile, type ReportRow, bless, floorFor, headroom, ratchet, tighten, violations, waivers } from "./lib.ts";

const budget = (over: Partial<Budget> = {}): Budget => ({
  id: 1, name: "config-cold-open", bucket: "B1", ring: "B", ceilingWire: 1000, ceilingDecoded: 1000, floorRatio: 0.5, ...over,
});
const row = (over: Partial<ReportRow> = {}): ReportRow => ({
  id: 1, name: "config-cold-open", bucket: "B1", ring: "B", wire: 1000, decoded: 1000, ratio: 1, frames: 1,
  projectedZstd: 400, integrity: { ok: true, what: "sha256" }, path: "synthetic", ...over,
});

test("the four assertions each fail on their own", () => {
  assert.deepEqual(violations([row()], [budget()]), []);
  const cases: [Partial<ReportRow>, string][] = [
    [{ wire: 1001 }, "wire 1001 B > ceilingWire 1000 B"],
    [{ wire: 900, decoded: 1001 }, "decoded 1001 B > ceilingDecoded 1000 B"],
    [{ wire: 100 }, "wire/decoded 0.1000 < floorRatio 0.5"],
    [{ integrity: { ok: false, why: "rebuilt 9 of 10 lines" } }, "integrity: rebuilt 9 of 10 lines"],
  ];
  for (const [over, expected] of cases) {
    const found = violations([row(over)], [budget()]);
    assert.equal(found.length, 1, JSON.stringify(found));
    assert.ok(found[0].includes(expected), found[0]);
  }
});

test("coverage: a budget without a row, a row without a budget, a moved scenario", () => {
  assert.ok(violations([], [budget()])[0].includes("budgeted but not in the report"));
  assert.ok(violations([row({ name: "new-thing" })], [])[0].includes("no budget"));
  assert.ok(violations([row({ ring: "A" })], [budget()])[0].includes("budget says #1 B1 ring B"));
  // Off unix the two fake-terminal rows are not measured and not asked for.
  assert.deepEqual(violations([], [budget({ id: 24, name: "terminal-attach-28k-scrollback", bucket: "B5" })], "win32"), []);
});

test("headroom and floors", () => {
  assert.equal(headroom(0), 0);
  assert.equal(headroom(94), 112);
  assert.equal(headroom(100_000), 102_000);
  assert.equal(floorFor(row({ projectedZstd: 400 })), 0.2);
  assert.equal(floorFor(row({ wire: 0, decoded: 0 })), 1);
});

test("--tighten only lowers; --bless sets from the measurement", () => {
  const { budgets, changes } = tighten([budget({ ceilingWire: 5000 }), budget({ name: "b", ceilingWire: 10 })], [row(), row({ name: "b" })]);
  assert.equal(budgets[0].ceilingWire, headroom(1000));
  assert.equal(budgets[1].ceilingWire, 10, "a ceiling under the measurement is never raised");
  assert.deepEqual(changes, ["config-cold-open: ceilingWire 5000 -> " + headroom(1000)]);
  assert.equal(bless([budget({ ceilingWire: 10 })], [row()])[0].ceilingWire, headroom(1000));
  assert.equal(bless([budget()], [row({ projectedZstd: 400 })])[0].targetWire, headroom(400), "the P14-3 target is the zstd projection");
});

test("the ratchet fails a raise, a lowered floor and a removal unless a waiver names the scenario", () => {
  const base = [budget(), budget({ id: 2, name: "config-warm-304" })];
  assert.deepEqual(ratchet(base, base, new Set()).problems, []);
  const head = [budget({ ceilingWire: 1100, floorRatio: 0.4 })];
  const { problems } = ratchet(base, head, new Set());
  assert.deepEqual(problems.sort(), [
    "config-cold-open: ceilingWire raised 1000 -> 1100",
    "config-cold-open: floorRatio lowered 0.5 -> 0.4",
    "config-warm-304: removed",
  ]);
  const excused = waivers(["fix\n\nWire-Budget-Raise: config-cold-open: the settings frame gained the theme\nWire-Budget-Raise: config-warm-304: merged into #1"]);
  assert.deepEqual(ratchet(base, head, excused).problems, []);
  assert.equal(waivers(["Wire-Budget-Raise: config-cold-open:"]).size, 0, "a waiver needs a reason");
  assert.ok(ratchet(base, [budget({ ceilingWire: 900 }), base[1]], new Set()).notes[0].includes("lowered"));
  assert.ok(ratchet(null, base, new Set()).notes[0].includes("is new"));
});

test("the checked-in budgets file names the 30 scenarios with ceilings and floors", () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
  const file = JSON.parse(readFileSync(resolve(root, "scripts/metrics/wire/budgets.json"), "utf8")) as BudgetsFile;
  assert.deepEqual(file.scenarios.map((s) => s.id), Array.from({ length: 30 }, (_, i) => i + 1));
  assert.equal(new Set(file.scenarios.map((s) => s.name)).size, 30);
  for (const s of file.scenarios) {
    assert.ok(s.ceilingWire >= 0 && s.ceilingDecoded >= 0, s.name);
    assert.ok(s.floorRatio > 0 && s.floorRatio <= 1, s.name);
    assert.ok(["A", "B", "C"].includes(s.ring), s.name);
  }
  assert.deepEqual(ratchet(file.scenarios, file.scenarios, new Set()).problems, []);
});
