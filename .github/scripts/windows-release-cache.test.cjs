"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { LEG_KEY_PREFIXES, WARM_LANE, WARM_RUN_TITLES, decideRefresh, refreshWindowsReleaseCache } = require("./windows-release-cache.cjs");

const HOUR = 60 * 60 * 1000;
const NOW = Date.parse("2026-12-22T12:00:00Z");
const hoursAgo = (hours) => new Date(NOW - hours * HOUR).toISOString();
const cache = (leg, ref = "refs/heads/goat2") => ({ ref, key: LEG_KEY_PREFIXES[leg] + "Windows_NT-x64-06e4d0f8-1e5c9672" });
const BOTH = [cache("win-x64"), cache("win-arm64")];
const run = (hours, conclusion = "success", title = "CI lane=warm-windows-native-cache goat2") => ({
  id: hours, display_title: title, status: conclusion === null ? "in_progress" : "completed", conclusion, created_at: hoursAgo(hours),
});
const decide = (overrides) => decideRefresh({
  now: NOW, caches: BOTH, runs: [run(48)], lockfileChangedAt: NOW - 100 * HOUR, toolchainChangedAt: NOW - 500 * HOUR, ...overrides,
});

test("current caches start nothing", () => {
  assert.equal(decide({}).warm, false);
});

test("a missing leg, or one saved only on another ref, starts a warm run", () => {
  assert.equal(decide({ caches: [] }).warm, true);
  assert.match(decide({ caches: [cache("win-x64")] }).reason, /win-arm64/);
  assert.equal(decide({ caches: [cache("win-x64"), cache("win-arm64", "refs/pull/7/merge")] }).warm, true);
  assert.equal(decide({ caches: [], runs: [] }).warm, true);
});

test("an unfinished warm run of either lane blocks another, whatever is missing", () => {
  for (const title of WARM_RUN_TITLES) assert.equal(decide({ caches: [], runs: [run(1, null, title), run(48)] }).warm, false, title);
  assert.equal(decide({ caches: [], runs: [run(1, null, "CI lane=full goat2"), run(48)] }).warm, true);
});

test("cooldown: 6 hours after a success, 24 hours after anything else", () => {
  assert.equal(decide({ caches: [], runs: [run(5)] }).warm, false);
  assert.equal(decide({ caches: [], runs: [run(6)] }).warm, true);
  for (const conclusion of ["failure", "cancelled", "timed_out"]) {
    assert.equal(decide({ caches: [], runs: [run(23, conclusion)] }).warm, false, conclusion);
    assert.equal(decide({ caches: [], runs: [run(24, conclusion)] }).warm, true, conclusion);
  }
});

test("a toolchain change refreshes at the next check, a lockfile change only after 3 days", () => {
  assert.equal(decide({ runs: [run(10)], toolchainChangedAt: NOW - 9 * HOUR }).warm, true);
  assert.equal(decide({ runs: [run(71)], lockfileChangedAt: NOW - HOUR }).warm, false);
  assert.equal(decide({ runs: [run(72)], lockfileChangedAt: NOW - HOUR }).warm, true);
  // A failed run does not count as having refreshed anything.
  assert.equal(decide({ runs: [run(30, "failure"), run(90)], lockfileChangedAt: NOW - 40 * HOUR }).warm, true);
});

function fakeGithub(caches, runs) {
  const dispatched = [];
  const actions = {
    getActionsCacheList: () => {},
    listWorkflowRuns: async () => ({ data: { workflow_runs: runs } }),
    createWorkflowDispatch: async (args) => { dispatched.push(args); },
  };
  const repos = { listCommits: async () => ({ data: [{ commit: { committer: { date: hoursAgo(200) } } }] }) };
  return { dispatched, github: { rest: { actions, repos }, paginate: async () => caches } };
}

test("the live entry point dispatches ci.yml's warm lane on goat2 once, or nothing", async () => {
  const context = { repo: { owner: "goat-si", repo: "goat" } };
  const core = { notice: () => {} };
  const missing = fakeGithub([], [run(48)]);
  await refreshWindowsReleaseCache({ github: missing.github, context, core, now: NOW });
  assert.deepEqual(missing.dispatched, [{ owner: "goat-si", repo: "goat", workflow_id: "ci.yml", ref: "goat2", inputs: { lane: WARM_LANE } }]);
  const current = fakeGithub(BOTH, [run(48)]);
  await refreshWindowsReleaseCache({ github: current.github, context, core, now: NOW });
  assert.deepEqual(current.dispatched, []);
});

test("keys, lane and run titles match ci.yml", () => {
  const ci = readFileSync(join(__dirname, "..", "workflows", "ci.yml"), "utf8");
  const job = ci.slice(ci.indexOf("\n  warm-windows-native-cache:\n"));
  const shared = /\n          shared-key: (\S+)\$\{\{ matrix\.key \}\}\n/.exec(job)?.[1];
  const legs = [...job.slice(0, job.indexOf("\n    env:\n")).matchAll(/\n          - key: (\S+)/g)].map((m) => m[1]);
  assert.deepEqual(Object.entries(LEG_KEY_PREFIXES), legs.map((leg) => [leg, `v0-rust-${shared}${leg}-`]));
  assert.match(ci, new RegExp(`\\n        options: \\[[^\\]]*\\b${WARM_LANE}\\b`));
  assert.ok(ci.includes("\nrun-name: CI ${{ github.event_name == 'workflow_dispatch' && format('lane={0}{1}', inputs.lane,"));
  assert.ok(WARM_RUN_TITLES.has(`CI lane=${WARM_LANE} goat2`));
});
