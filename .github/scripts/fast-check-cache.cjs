"use strict";

/**
 * Starts ci.yml's lane=warm-fast-cache when a dependency cache of Fast Rust check or Fast Windows Rust check is missing or
 * out of date. Called from .github/workflows/fast-check-cache-refresh.yml. The rules are those of windows-release-cache.cjs:
 * a Cargo.lock change waits up to three days, because an older entry still restores most dependencies.
 */

const { decideRefresh, refreshWindowsReleaseCache } = require("./windows-release-cache.cjs");

const WARM_LANE = "warm-fast-cache";
const FAST_CHECK = {
  lane: WARM_LANE,
  // Start of the entry names rust-cache writes for ci.yml's warm-hosted-rust-cache and warm-hosted-windows-cache.
  prefixes: { linux: "v0-rust-fast-check-Linux-x64-", windows: "v0-rust-fast-check-windows-Linux-x64-" },
  // ci.yml's run-name for the two lanes that run those jobs.
  titles: new Set([`CI lane=${WARM_LANE} goat2`, "CI lane=warm-hosted-cache goat2"]),
};

const decideFastCheckRefresh = (state) => decideRefresh({ ...state, target: FAST_CHECK });
const refreshFastCheckCache = (api) => refreshWindowsReleaseCache({ ...api, target: FAST_CHECK });

module.exports = { FAST_CHECK, decideFastCheckRefresh, refreshFastCheckCache };
