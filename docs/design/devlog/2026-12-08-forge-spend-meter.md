# Forge spend meter (RL-C1)

## Goal

Measure GOAT's GitHub API spend per credential and operation, expose it in `host.diagnostics` and an
hourly host log line, and compare one simulated hour against T3 Code (owner goal: GOAT spends fewer
GitHub points than T3 Code for the same workload). This slice measures; RL-C2 and RL-C4 change
behaviour. Result: [forge-api-spend.md](../forge-api-spend.md).

## Baseline & Audit Evidence

Base `origin/goat2` `025fedd378` (fetched 2026-12-08, branch already up to date). T3 Code
`e4cf750abd` read-only. RL-C2 `026a140b4b`. Two earlier runs stopped after investigation; their
findings still hold and shaped the design:

- The host rejects reply frames with unknown top-level fields
  (`crates/goat2-host-forge/src/forge/helper/receive.rs:12-18` at base), so spend cannot ride on every
  reply; it is a new method an older helper answers `bad_request`.
- An `x-ratelimit-used` difference is account-wide and cannot be attributed to one request when
  requests overlap or other hosts share the account. Spend uses GitHub's per-response
  `rateLimit.cost` only, and labels everything else an estimate.

## Decisions

- Cost source: the GraphQL middleware (`gitHubGraphQlClient.ts`) adds
  `goatRateLimit:rateLimit{cost}` to every query operation it sends and strips it from the answer
  before decoding. Deviation from "add it to each document": one insertion point covers every
  document goat2 sends, including generated v1 documents marked "Do not edit", the dynamic watch
  batch and resolver-batched queries, with one manifest change instead of ~40. Mutations have no
  `rateLimit` and count as one-point estimates.
- Counters live in `GitHubRequestPolicy` keyed by host and credential scope (the same key as
  refusals), in clock-hour windows (current and previous), bounded to 64 credentials, 64 operations
  per hour (then `other`) and 16 REST route templates per operation (then `other`). REST routes are
  templates from a fixed vocabulary (`restRouteTemplate`); 304 is counted apart and costs nothing.
- Transport: `quota.spend` with `{credential, pauses?}`. The host asks only a helper already running
  (never starts one), only with the credential it would use for that origin now, fenced like a PR
  write. Any failure shows `spend: {status: "unavailable"}`.
- Host log: `forge_spend` info line per GitHub credential every hour through
  `HostDiagnostics::host_log().record` (the tracing filter defaults to warn, so a tracing info
  event would be dropped).

## Implementation

Helper: `apps/forge-helper/v1/packages/source-control-github/src/server/GitHubRequestPolicy.ts`
(meter, `restRouteTemplate`), `gitHubGraphQlClient.ts` (`withRateLimitCost`), `GitHubRest.ts`
(route), `apps/forge-helper/src/drivers/github.ts` and `registry.ts` (`spendReport`),
`apps/forge-helper/src/server.ts` and `validation.ts` (`quota.spend`, closed `parseSpendReport`),
`apps/forge-helper/PROTOCOL.md`, `apps/forge-helper/v1/manifest.json` (three adapted hashes).
Host: `crates/goat2-host-forge/src/forge/helper/spend.rs` (closed decode), `helper/scoped.rs`
(`dispatch_quota_spend`), `forge/mod.rs` (trait default), `forge/pr_writes.rs`
(`ForgeService::dispatch_quota_spend`), `forge/spend_host.rs` (`forge_quota_with_spend`),
`crates/goat2-host-diagnostics/src/host_diagnostics.rs` (`ForgeQuotaDiagnostics.spend`, optional),
`crates/goat2-host-core/src/diagnostics/mod.rs`, `core/commands.rs`, `core/host_services.rs`,
`core/host_lifecycle.rs`. `pr_watch*` and `pr_sync*` untouched (RL-C4).

## Verification

Failing first (observed): `test/v1/github-spend.test.ts` before the meter existed:
`SyntaxError: The requested module '.../gitHubGraphQlClient.ts' does not provide an export named
'withRateLimitCost'` (1 file failed). After the policy change, 5 of 8 still failed (REST 304 count,
overflow bound, estimate/refused/held, hourly windows, route vocabulary) until the vocabulary and
test wrappers were fixed; then 8/8 pass. Rust red: see the mutation checks below.

Rust red (observed, mutation): with the credential check in `spend_host.rs` and the running-helper
check in `helper/scoped.rs` disabled, `cargo test -p goat2-host-forge spend` failed
`another_credential_never_asks_for_this_ones_spend` and `a_stopped_helper_is_never_started_for_spend`
(5 passed, 2 failed); restored, 7/7 pass.

Gates (observed 2026-12-08 on this branch, disk preflight ok with 405 GB free, 1-minute load 5-12):

- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `python3 scripts/v1-lift.py --check`:
  1436 lifted, 0 problems.
- forge-helper suite, concurrency 4: 234/234 and 314/314 pass.
- `node scripts/check-v1.ts` (forge-helper lift): the three adapted files match their new hashes;
  2 pre-existing drift errors (`packages/v1/contracts/src/botProfile.ts`, `channelGateway.ts`) also
  fail on the untouched base.
- `apps/web`: `pnpm exec vitest run --project unit src/host/fakeHost`: 10 files, 34 tests pass.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated --test roundtrip`: pass,
  no generated file changed.
- `cargo fmt --check`: clean. `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host
  --all-targets -- -D warnings`: exit 0. `cargo check -p goat2-host-core -p goat2-host --tests`: exit 0.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: 460 passed.
- Diagnostics handler: `cargo test -p goat2-host-core --lib diagnostics::`: 3 passed, including
  `forge_quota_shows_spend_by_operation_and_unavailable_for_an_older_helper`.

After the gates above, `origin/goat2` moved to `f96df04df1` (10 commits; overlaps in
`registry.ts`, `PROTOCOL.md`, `host_lifecycle.rs`, `host.rs`) and the branch was rebased onto it
without conflicts. Re-run on the rebased head: forge-helper typecheck and suite (234/234, 318/318),
`cargo fmt --check`, the clippy gate, `cargo check -p goat2-host-core -p goat2-host --tests`,
`cargo test -p goat2-host-forge` (461 passed on a quiet run; a first run alongside the helper suite
failed 4 `vcs_broadcaster` file-watch tests that then passed alone, 13/13, and in the full rerun), the
diagnostics tests, `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`
and the web fake-host tests: all pass. The contracts bless/roundtrip run is from before the rebase
(no contracts file changed in either).

NOT RUN: independent review (this lane cannot start subagents); a real GitHub hour (quota exhausted;
the scenario uses a fake GitHub); T3 Code executed (its numbers are estimates); full
`cargo test -p goat2-host-core` beyond the diagnostics tests; Windows/Linux runs.

## Scenario

`apps/forge-helper/test/v1/github-spend-scenario.test.ts` drives the hour through the real adapter;
cost formula in `test/v1/github-cost.ts`. GOAT 615 points/hour (604 metered + ~11 `gh` estimate),
609 with RL-C2 as written, 309 with chips reading nothing periodically; T3 Code ~281 (ESTIMATE).
Largest consumer: the desktop chip's 60-second detail subscription, 300/hour.

## Open

- RL-C2 at `026a140b4b` keeps the chip's `subscribe_pull_request`; the brief's "chips read nothing
  periodically" needs that removed too to reach 309.
- RL-C4 linked batching would take GOAT to ~273, below T3's estimate.
- `ReviewThreads` (14 points per watch activity read) and the detail read's four enrichment queries
  are the next consumers.

