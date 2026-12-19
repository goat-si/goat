"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const t = require("./triage-labels.cjs");

const GROUPS = new Set(["type", "maintainer", "priority", "area", "os"]);

test("every taxonomy label is a valid GitHub label", () => {
  const names = new Set();
  for (const label of t.LABELS) {
    assert.ok(GROUPS.has(label.group), label.name);
    assert.ok(label.name.length > 0 && label.name.length <= 50, label.name);
    assert.ok(label.description.length > 0 && label.description.length <= 100, label.name);
    assert.match(label.color, /^[0-9a-f]{6}$/i, label.name);
    assert.ok(!names.has(label.name), "duplicate " + label.name);
    names.add(label.name);
  }
});

test("the taxonomy keeps goat-si/goat's existing area label format", () => {
  for (const name of ["area:web", "area:desktop", "area:mobile", "area:pen", "area:ci", "area:memory", "area:goat-bot", "area:server", "area:remote", "area:providers"]) {
    assert.ok(t.LABEL_BY_NAME.has(name), name);
  }
  for (const label of t.LABELS) assert.doesNotMatch(label.name, /^(?:area|os): /, label.name);
  for (const name of ["bug", "enhancement", "documentation", "chore", "ux", "duplicate", "invalid", "wontfix", "needs-info", "roadmap", "upstream-tracking", "priority: P0", "priority: P1", "priority: P2", "priority: P3", "os:macos", "os:linux", "os:windows", "os:ios", "os:android"]) {
    assert.ok(t.LABEL_BY_NAME.has(name), name);
  }
});

test("every label a rule can produce is an automatic taxonomy label", () => {
  const produced = new Set();
  for (const [, labels] of t.AREA_PATH_RULES) for (const label of labels) produced.add(label);
  for (const [, label] of t.AREA_TITLE_RULES) produced.add(label);
  for (const label of Object.values(t.SCOPE_AREAS)) produced.add(label);
  for (const [, label] of t.OS_PATH_RULES) produced.add(label);
  for (const [, label] of t.OS_TITLE_RULES) produced.add(label);
  for (const label of Object.values(t.PREFIX_TO_TYPE)) produced.add(label);
  for (const label of Object.values(t.TAG_TO_TYPE)) produced.add(label);
  for (const name of produced) {
    const spec = t.LABEL_BY_NAME.get(name);
    assert.ok(spec, "missing taxonomy entry for " + name);
    assert.notEqual(spec.auto, false, name + " is maintainer-only");
  }
  for (const name of ["duplicate", "invalid", "wontfix", "needs-info", "roadmap", "upstream-tracking", "area:server"]) {
    assert.equal(t.LABEL_BY_NAME.get(name).auto, false, name);
    assert.ok(!produced.has(name), name);
  }
});

test("stripQuoted drops quoted and code text but keeps apostrophes", () => {
  assert.equal(t.stripQuoted("shows 'only on the host desktop app' now").replace(/\s+/g, " "), "shows now");
  assert.equal(t.stripQuoted("fails (" + "\x60brain_fence\x60" + " on peers)").replace(/\s+/g, " "), "fails ( on peers)");
  assert.equal(t.stripQuoted("it doesn't start"), "it doesn't start");
  assert.equal(t.stripQuoted('say "desktop host" twice').replace(/\s+/g, " "), "say twice");
  assert.equal(t.stripQuoted(null), "");
});

test("humanTouchedGroups ignores the Actions bot and labels outside the taxonomy", () => {
  assert.deepEqual([...t.humanTouchedGroups([
    { event: "labeled", label: { name: "bug" }, actor: { login: "github-actions[bot]" } },
    { event: "labeled", label: { name: "ci:web" }, actor: { login: "maintainer" } },
    { event: "commented", actor: { login: "maintainer" } },
  ])], []);
  const touched = t.humanTouchedGroups([
    { event: "unlabeled", label: { name: "bug" }, actor: { login: "maintainer" } },
    { event: "labeled", label: { name: "area:remote" }, actor: { login: "maintainer" } },
  ]);
  assert.deepEqual([...touched].sort(), ["area", "type"]);
  assert.deepEqual([...t.humanTouchedGroups(null)], []);
  assert.deepEqual([...t.humanTouchedGroups([{ event: "labeled", label: { name: "os:ios" }, actor: null }])], ["os"]);
});

test("botOwnedLabels keeps only labels whose latest add came from the bot", () => {
  const bot = { login: "github-actions[bot]" };
  const owned = t.botOwnedLabels([
    { event: "labeled", label: { name: "bug" }, actor: bot },
    { event: "labeled", label: { name: "chore" }, actor: bot },
    { event: "labeled", label: { name: "chore" }, actor: { login: "maintainer" } },
    { event: "labeled", label: { name: "ux" }, actor: null },
  ]);
  assert.deepEqual([...owned], ["bug"]);
});

test("labelsOf accepts label objects and strings", () => {
  assert.deepEqual(t.labelsOf([{ name: "bug" }, "area:web", null, { name: "" }]), ["bug", "area:web"]);
  assert.deepEqual(t.labelsOf(undefined), []);
});
