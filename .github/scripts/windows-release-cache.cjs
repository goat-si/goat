"use strict";

/**
 * Decides when goat2 needs a new native Windows release cache and starts ci.yml's warm job for it.
 * Called from .github/workflows/windows-release-cache-refresh.yml. fast-check-cache.cjs uses the same rules for the caches
 * of the Fast Rust checks.
 *
 * rust-cache falls back to the newest entry with the same toolchain and environment when only the lockfile differs, so
 * a Cargo.lock change costs a partial rebuild and waits up to three days. A missing entry or a new toolchain costs a
 * full build and is refreshed at the next check.
 */

const HOUR = 60 * 60 * 1000;
const BRANCH = "goat2";
const CACHE_REF = "refs/heads/goat2";
const WARM_WORKFLOW = "ci.yml";
const WARM_LANE = "warm-windows-native-cache";
// Start of the entry names rust-cache writes for ci.yml's warm-windows-native-cache legs.
const LEG_KEY_PREFIXES = {
  "win-x64": "v0-rust-goat2-release-v2-win-x64-",
  "win-arm64": "v0-rust-goat2-release-v2-win-arm64-",
};
// ci.yml's run-name for the two lanes that run that job.
const WARM_RUN_TITLES = new Set(["CI lane=warm-windows-native-cache goat2", "CI lane=warm-hosted-cache goat2"]);
const WINDOWS_RELEASE = { lane: WARM_LANE, prefixes: LEG_KEY_PREFIXES, titles: WARM_RUN_TITLES };
const COOLDOWN = 6 * HOUR;
const FAILED_COOLDOWN = 24 * HOUR;
const LOCKFILE_MAX_AGE = 72 * HOUR;

/** Returns { warm, reason }. Times are epoch milliseconds; runs and caches are GitHub API objects. */
function decideRefresh({ now, caches, runs, lockfileChangedAt, toolchainChangedAt, target = WINDOWS_RELEASE }) {
  const warmRuns = runs
    .filter((run) => target.titles.has(run.display_title))
    .map((run) => ({ ...run, createdAt: Date.parse(run.created_at) }))
    .sort((a, b) => b.createdAt - a.createdAt);
  const active = warmRuns.find((run) => run.status !== "completed");
  if (active) return { warm: false, reason: `warm run ${active.id} is ${active.status}` };

  const last = warmRuns[0];
  if (last) {
    const cooldown = last.conclusion === "success" ? COOLDOWN : FAILED_COOLDOWN;
    if (now - last.createdAt < cooldown) {
      return { warm: false, reason: `warm run ${last.id} (${last.conclusion}) started less than ${cooldown / HOUR} hours ago` };
    }
  }

  const missing = Object.entries(target.prefixes)
    .filter(([, prefix]) => !caches.some((cache) => cache.ref === CACHE_REF && cache.key.startsWith(prefix)))
    .map(([leg]) => leg);
  if (missing.length > 0) return { warm: true, reason: `no cache on ${BRANCH} for ${missing.join(" and ")}` };

  const warmedAt = warmRuns.find((run) => run.conclusion === "success")?.createdAt ?? 0;
  if (toolchainChangedAt > warmedAt) return { warm: true, reason: "rust-toolchain.toml changed after the last successful warm run" };
  if (lockfileChangedAt > warmedAt) {
    if (now - warmedAt >= LOCKFILE_MAX_AGE) return { warm: true, reason: "Cargo.lock changed and the cache is at least 3 days old" };
    return { warm: false, reason: "Cargo.lock changed, but the cache is less than 3 days old and still restores in part" };
  }
  return { warm: false, reason: "both caches are current" };
}

async function lastChange(github, repo, path) {
  const { data } = await github.rest.repos.listCommits({ ...repo, sha: BRANCH, path, per_page: 1 });
  const at = Date.parse(data[0]?.commit?.committer?.date ?? "");
  if (Number.isNaN(at)) throw new Error(`no commit date for ${path} on ${BRANCH}`);
  return at;
}

async function refreshWindowsReleaseCache({ github, context, core, now = Date.now(), target = WINDOWS_RELEASE }) {
  const repo = { owner: context.repo.owner, repo: context.repo.repo };
  const caches = await github.paginate(github.rest.actions.getActionsCacheList, { ...repo, ref: CACHE_REF, per_page: 100 });
  // The newest 100 dispatched runs reach back more than a week, further than any rule above looks.
  const { data } = await github.rest.actions.listWorkflowRuns({
    ...repo, workflow_id: WARM_WORKFLOW, event: "workflow_dispatch", branch: BRANCH, per_page: 100,
  });
  const decision = decideRefresh({
    now,
    target,
    caches,
    runs: data.workflow_runs,
    lockfileChangedAt: await lastChange(github, repo, "Cargo.lock"),
    toolchainChangedAt: await lastChange(github, repo, "rust-toolchain.toml"),
  });
  if (decision.warm) {
    await github.rest.actions.createWorkflowDispatch({ ...repo, workflow_id: WARM_WORKFLOW, ref: BRANCH, inputs: { lane: target.lane } });
  }
  core.notice(`${decision.warm ? "Started a warm run" : "No warm run"}: ${decision.reason}`);
  return decision;
}

module.exports = { LEG_KEY_PREFIXES, WARM_LANE, WARM_RUN_TITLES, decideRefresh, refreshWindowsReleaseCache };
