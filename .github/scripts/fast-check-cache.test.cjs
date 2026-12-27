"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { FAST_CHECK, decideFastCheckRefresh, refreshFastCheckCache } = require("./fast-check-cache.cjs");

const HOUR = 60 * 60 * 1000;
const NOW = Date.parse("2026-12-27T12:00:00Z");
const hoursAgo = (hours) => new Date(NOW - hours * HOUR).toISOString();
const cache = (leg) => ({ ref: "refs/heads/goat2", key: FAST_CHECK.prefixes[leg] + "3476d116-2712ec79" });
const BOTH = [cache("linux"), cache("windows")];
const run = (hours, title = "CI lane=warm-fast-cache goat2") => ({
  id: hours, display_title: title, status: "completed", conclusion: "success", created_at: hoursAgo(hours),
});
const decide = (overrides) => decideFastCheckRefresh({
  now: NOW, caches: BOTH, runs: [run(48)], lockfileChangedAt: NOW - 100 * HOUR, toolchainChangedAt: NOW - 500 * HOUR, ...overrides,
});
const workflow = (name) => readFileSync(join(__dirname, "..", "workflows", name), "utf8");

test("a missing cache starts a warm run, and a cache of the other platform does not hide it", () => {
  assert.equal(decide({}).warm, false);
  assert.match(decide({ caches: [cache("linux")] }).reason, /for windows$/);
  assert.match(decide({ caches: [cache("windows")] }).reason, /for linux$/);
});

test("only runs that warm these caches count for the cooldown", () => {
  for (const title of FAST_CHECK.titles) assert.equal(decide({ caches: [], runs: [run(1, title)] }).warm, false, title);
  assert.equal(decide({ caches: [], runs: [run(1, "CI lane=warm-windows-native-cache goat2")] }).warm, true);
});

test("a changed lockfile waits three days, a changed toolchain does not", () => {
  assert.equal(decide({ runs: [run(71)], lockfileChangedAt: NOW - HOUR }).warm, false);
  assert.equal(decide({ runs: [run(72)], lockfileChangedAt: NOW - HOUR }).warm, true);
  assert.equal(decide({ runs: [run(10)], toolchainChangedAt: NOW - HOUR }).warm, true);
});

test("the entry point dispatches lane=warm-fast-cache on goat2, or nothing", async () => {
  const start = async (caches) => {
    const dispatched = [];
    const github = {
      paginate: async () => caches,
      rest: {
        actions: {
          getActionsCacheList: () => {},
          listWorkflowRuns: async () => ({ data: { workflow_runs: [run(48)] } }),
          createWorkflowDispatch: async (args) => { dispatched.push(args); },
        },
        repos: { listCommits: async () => ({ data: [{ commit: { committer: { date: hoursAgo(200) } } }] }) },
      },
    };
    await refreshFastCheckCache({ github, context: { repo: { owner: "goat-si", repo: "goat" } }, core: { notice: () => {} }, now: NOW });
    return dispatched;
  };
  assert.deepEqual(await start([]), [{ owner: "goat-si", repo: "goat", workflow_id: "ci.yml", ref: "goat2", inputs: { lane: "warm-fast-cache" } }]);
  assert.deepEqual(await start(BOTH), []);
});

test("keys and lane match ci.yml, and the workflow runs the rules from goat2", () => {
  const ci = workflow("ci.yml");
  const sharedKey = (job) => {
    const block = ci.slice(ci.indexOf("\n  " + job + ":\n"));
    assert.match(/\n    if: (.+)\n/.exec(block)?.[1] ?? "", /inputs\.lane == 'warm-fast-cache'/, job);
    return "v0-rust-" + /\n          shared-key: (\S+)\n/.exec(block)?.[1] + "-Linux-x64-";
  };
  assert.deepEqual(FAST_CHECK.prefixes, { linux: sharedKey("warm-hosted-rust-cache"), windows: sharedKey("warm-hosted-windows-cache") });
  assert.match(ci, /\n        options: \[[^\]]*\bwarm-fast-cache\b/);
  const refresh = workflow("fast-check-cache-refresh.yml");
  assert.match(refresh, /require\('\.\/\.github\/scripts\/fast-check-cache\.cjs'\)/);
  assert.match(refresh, /\n          ref: \$\{\{ github\.event\.repository\.default_branch \}\}\n/);
  assert.match(refresh, /\n  schedule:\n/);
  assert.match(refresh, /\n    runs-on: ubuntu-latest\n/);
  assert.doesNotMatch(refresh, /\n  pull_request/);
});
