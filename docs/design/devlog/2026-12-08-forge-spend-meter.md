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
  `goatRateLimit:rateLimit{cost}` to the query operation each request runs (the one
  `operationName` selects, else the only one) and strips it from the answer before decoding. A
  small tokenizer that skips whitespace, commas, comments, strings and block strings finds that
  operation's selection set; fragments and other operations are untouched, and a document it
  cannot read is sent unchanged and counted as an estimate (review round 1). Deviation from "add it to each document": one insertion point covers every
  document goat2 sends, including generated v1 documents marked "Do not edit", the dynamic watch
  batch and resolver-batched queries, with one manifest change instead of ~40. Mutations have no
  `rateLimit` (the vendored `packages/v1/source-control-github/schema/github.graphql` has it on
  `Query` only, not on `Mutation`) and count as one-point estimates.
- Counters live in `GitHubRequestPolicy` keyed by host and credential scope (the same key as
  refusals), in clock-hour windows (current and previous), bounded to 64 credentials, 64 operations
  per hour (then `other`) and 16 REST route templates per operation (then `other`). REST routes are
  templates from a fixed vocabulary (`restRouteTemplate`); 304 is counted apart and costs nothing.
- Transport: `quota.spend` with `{credential, pauses?}`. The host asks only a helper already running
  (never starts one), only with the credential it would use for that origin now, fenced like a PR
  write. Any failure shows `spend: {status: "unavailable"}`.
- Host log: `forge_spend` info line per GitHub credential every hour, naming the credential only
  as `forge`, `instance` (`github.com` or `enterprise`), `source` and an 8-hex HMAC tag keyed by a
  per-process random key (stable for one host run, never across restarts), through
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

## Review round 1 (2026-12-08)

Base moved to `origin/goat2` `19c4e67153` (4 commits, no file overlap); rebased without conflicts.
Each code finding got a test that failed first (observed):

- P1 log privacy (`crates/goat2-host-core/src/diagnostics/mod.rs`): `forge_spend_log_fields` wrote
  `origin` and `account` into the shared info log. Now `forge`, `instance`, `source` and
  `credential_log_tag`. Red: `forge_spend_log_line_names_no_host_account_or_url_for_an_enterprise_credential`
  failed with `ghe in "https://ghe.acme-corp.example:8443"`. Green: it checks every key and value of
  the line for host, port, account, URL, repos/owner, fingerprint and token, the tag's shape, that it
  is stable, and that two credentials on one host differ. `host.diagnostics` keeps forgeQuota's
  conventions (origin and account as before for the owner's local view, never a fingerprint or
  token); the test also checks the `spend` subtree names neither host nor account.
- P2 cost injection (`gitHubGraphQlClient.ts`): red, probing the old scanner: a `#` comment holding
  `{` put the alias inside the comment; a `(` in a comment, a block-string default and a fragment
  before the query were left uninstrumented; with two operations it instrumented the first query
  even when `operationName` chose the second query or a mutation; the new test failed at the first
  of these. Green: `test/v1/github-spend.test.ts` checks each form with `graphql`'s parser (the alias
  is the first root field of the selected operation, removing it prints the original document),
  runs every `GraphQL.query`/`GraphQL.mutation` document the helper ships (queries instrumented,
  mutations untouched), refuses broken documents, and shows the stripped answer is byte-identical
  to the un-instrumented one, raw and through the adapter. No runtime dependency was added
  (`graphql` stays a devDependency), so the packaged helper's dependency closure is unchanged.
- P2 lifecycle race (`crates/goat2-host-forge/src/forge/helper/scoped.rs`, `process.rs`): the spend
  request holds the ready generation it checked (`Inner::ready_generation`, which never starts one)
  and, before sending, returns unavailable unless that generation is still the ready one. Red:
  `spend_is_bound_to_the_ready_helper_it_checked` panicked `Timeout` (the request went to the
  replacement helper). Green: unavailable for a replaced and for a stopped helper, the replacement
  receives nothing, the machine stays `Stopped`.
- P2 latency (`crates/goat2-host-forge/src/forge/spend_host.rs`): one 5 s deadline for the whole
  read, four credentials at a time, in report order. Red (paused clock, 3 credentials):
  `one deadline for the whole read, took 15s`. Green with 6 credentials (more than the bound): every
  credential reached the stalled helper, all show unavailable, within 5 s. The reads are boxed
  into a `Vec` first because a stream over a borrowing closure failed rustc's higher-ranked `Send`
  check where `host_services.rs` spawns the hourly loop.
- P2 labels (`docs/design/forge-api-spend.md`): every point figure, the headline GOAT/T3 comparison
  included, is labelled modelled (calls counted by the meter, costs from `github-cost.ts`) or
  estimated, with what would make it measured: one budgeted real-GitHub hour reading
  `rateLimit.cost`.
- Note, no change: `quota.spend` goes through `restore_frame` like other requests, so a helper
  that has not answered this credential yet gets its stored pauses with the spend request; the
  helper then reports its own pauses, as after any first request. Reading spend never clears or
  extends a pause.

Gates on the rebased head (observed 2026-12-08, disk preflight ok with 539 GB free, 1-minute load
5-11): `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check`
1436 lifted, 0 problems; `node scripts/check-v1.ts` only the 2 pre-existing drift errors above;
forge-helper suite at concurrency 4: 234/234 and 321/321; `apps/web` fake-host unit tests 34/34;
`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated --test roundtrip` pass, no
generated file changed; `cargo fmt --check` clean; `cargo clippy -p goat2-contracts -p
goat2-host-forge -p goat2-host-core -p goat2-host --all-targets -- -D warnings` exit 0; `cargo check
-p goat2-host-core -p goat2-host --tests` exit 0; `cargo test -p goat2-host-core --lib diagnostics::`
4 passed. `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: the first run (load 11) failed the
same 4 `vcs_broadcaster` file-watch tests as before (30 s waits for a file event, code this slice does
not touch); alone 13/13, then the full rerun 463 passed. Packaged helper smoke
(`pnpm run smoke`): OK on Node v26.12.1, 86 runtime packages.

Then `origin/goat2` moved to `ebb1bf7b18` (#4585, `goat2-host-core` `phone_policy` only) and
`aabf642010` (#4584-#4589; #4589 touches `host_lifecycle.rs` next to this branch's one added line);
rebased cleanly each time and, on `aabf642010`, re-ran `pnpm -r typecheck`, `pnpm check:ratchets`, `v1-lift --check`,
`cargo fmt --check`, the clippy gate, `cargo check -p goat2-host-core -p goat2-host --tests` and the
diagnostics tests: all pass. Not re-run after that rebase (inputs unchanged): forge-helper suite,
web fake-host, contracts bless, `cargo test -p goat2-host-forge`, smoke.

NOT RUN (round 1): independent re-review; full `cargo test -p goat2-host-core` beyond the
diagnostics tests; a real GitHub hour; Windows/Linux runs.

## Scenario

`apps/forge-helper/test/v1/github-spend-scenario.test.ts` drives the hour through the real adapter;
cost formula in `test/v1/github-cost.ts`. GOAT ~615 modelled points/hour (~604 for metered calls, costs from the fake's formula, + ~11 `gh` estimate),
609 with RL-C2 as written, 309 with chips reading nothing periodically; T3 Code ~281 (ESTIMATE).
Largest consumer: the desktop chip's 60-second detail subscription, 300/hour.

## Open

- RL-C2 at `026a140b4b` keeps the chip's `subscribe_pull_request`; the brief's "chips read nothing
  periodically" needs that removed too to reach 309.
- RL-C4 linked batching would take GOAT to ~273, below T3's estimate.
- `ReviewThreads` (14 points per watch activity read) and the detail read's four enrichment queries
  are the next consumers.

