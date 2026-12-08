# Forge: open PR surface polls (RL-C5)

## Goal

Open pull request surfaces (`subscribe_pull_request` from the desktop, web or phone client, or a
peer host's panel) spend far fewer GitHub GraphQL points than today and fewer than T3 Code. The
owner's 11 hosts share one GitHub account and exhaust 5,000 points an hour in about 20 minutes
(refusals seen on `getPullRequestDetail` and `watchFingerprintBatch`).

## Baseline & Audit Evidence

- Baseline: `origin/goat2` 025fedd378 (branch started), rebased onto 3487612095 before the gates.
- Audit (RL-C3, scratch, not in the repository): "Subscribed visible surfaces" and slice 0.
- Inferred from code @ 025fedd378: `crates/goat2-host-ports/src/forge/ws.rs:1069-1150` ran one loop per
  subscription. Each loop held its own lease and called full detail every `open_interval` (60 s),
  every `checks_pending_interval` (15 s) while checks were pending, and every 10 min once merged
  (`:1044-1062`). The only bound was the 60-second credential-scoped read cache
  (`crates/goat2-host-forge/src/forge/mod.rs:45-46`). One full detail is the core GraphQL query plus
  up to five optional enrichments (`apps/forge-helper/src/drivers/github.ts:864-908`).
- The host already has a batched GitHub fingerprint (`ForgeHost::pull_request_watch_fingerprints`,
  `crates/goat2-host-forge/src/forge/pr_writes.rs:503-640`; helper
  `apps/forge-helper/src/drivers/github-watch-batch.ts`). It sends one request per credential identity
  for up to 10 PRs, and its `status` digest moves with state, mergeability, head and check-run counts by state.
- T3 Code @ e4cf750abd (read-only reference): the PR detail query goes stale after 60 s and refreshes on
  scoped refresh signals (`packages/client-runtime/src/state/pullRequests.ts:1604-1605`). Linked
  summaries refresh every 60 s (`:1426-1427`). The server caches detail for 60 s and checks for 15 s
  (`apps/server/src/pullRequest/PullRequestService.ts:137`, `:141`). Only the watch reactor asks a
  fingerprint before reading (`apps/server/src/orchestration-v2/PullRequestWatchReactor.ts:624`).
  Relevant commits: `fc9af1f948` (one stream per scope, none after the last subscriber),
  `0ea3c0243f` (paint from held data), `e1494ae25b` (action result updates clients).

## Decisions

- One poll hub per host (`crates/goat2-host-forge/src/forge/host/surface_polls.rs`). Subscribers share a group keyed by
  credential scope (`CredentialIdentity::watch_scope_key`, read when the surface opens), cwd and PR. A
  surface whose credential cannot be read gets an unshared scope. Each group has one lease, one held
  detail and at most one read in flight. A joining subscriber is painted from the held detail with no read.
- One task polls every group and exits when the last group closes. A pass makes one batched fingerprint
  request per credential identity. Detail is read only when:
  - a group is new or invalidated (`invalidate_pr`, PR writes, pushes, Lagged invalidation channel);
  - its fingerprint changed (any of `status`, `remarks`, `updated`);
  - its last read is 10 minutes old (open PRs only; merged or closed PRs never reconcile).
- Cadence follows the held detail: pending checks 15 s, open 60 s, merged or closed 10 min. Closed
  surfaces used to poll at the open cadence. A pass also takes groups due within half their interval,
  so groups opened at different times share one batched request after their first pass.
- Freshness: a read after a fingerprint change or a reconcile first drops cached reads stored
  before the pass began. A new or invalidated surface reuses a cached read up to 10 s old, so the
  web detail surface's own concurrent `pull_request_get` serves both. Reads in flight are shared.
- Unsupported forges (credential-free fake service in tests, non-GitHub providers) and PRs GitHub returned
  no fingerprint for keep the old cadence read, bounded by the cache and now shared by all subscribers. A
  rate-limited fingerprint batch reads only for surfaces that were just opened.
- Item 4 (an action result updates subscribers without a confirming reread) is not done: the helper's
  action result is a summary, and subscribers need a full detail. Patching held detail from a summary is not small.
  Follow-up below. After a write, the hub still reads once through the existing invalidation, the same count as before.
- Round 1 review (2026-12-08), fixed:
  - P1-a credential pinning. A group was keyed by the credential scope read when the first surface
    opened, but its lease reads under whatever the credential is at read time. A read now returns the
    identity it was admitted and verified under (`ReadStamp`, `crates/goat2-host-forge/src/forge/mod.rs`).
    A detail read under another scope rekeys the group to that scope before it is published (`rekey`
    in `surface_polls.rs`): a later subscriber of the old scope no longer finds the group, and the
    held detail records the scope it was read under, so a joiner is painted only from its own scope.
    A read fenced by a rotation mid-read (`ForgeError::Invalidated`) is read again once on the next
    pass instead of being shown as an error.
  - P1-b stale baseline. A read now also returns when the network read behind it began (cache
    entries and shared flights keep that time). A fingerprint becomes the baseline only when the
    detail read began at or after the fingerprint request; a detail served from an older cache entry
    or an older shared flight leaves the baseline empty, so the next fingerprint reads once. Cost: one
    extra read after a surface opens on a client's own cached read, and one after a credential rotation.
  - P2. Detail reads run as their own tasks and publish when they end; a group with a read in flight
    sits out passes (still at most one read per group). A slow read no longer holds up other groups.
    A pass stops waiting on its fingerprint batch once every surface it covered closed.
- `ws.rs` now forwards hub updates (deduped by the last sent detail, every error forwarded) instead of
  polling itself.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_forge_rlc5_surface_polls` | RL-C5 implementation sub-agent | host forge surface polls | see final report (2026-12-08) |

## Verification Proofs

Red first, observed now. The tests ran against a skeleton that kept the old one-loop-per-subscriber
behavior behind the new API (`RUST_TEST_THREADS=4 cargo test -p goat2-host-forge --lib surface_polls`):
7 failed, 2 passed. The two that passed (unsupported-forge fallback and credential separation) also
held on the old code. Excerpts:

```
a_merged_pr_polls_its_fingerprint_every_10_minutes_and_never_reconciles: left: (0, 4) right: (4, 1)
a_changed_fingerprint_reads_detail_exactly_once_for_every_client: unchanged again: no further read left: 4 right: 2
explicit_refresh_forces_one_read_and_no_confirming_reread: left: 4 right: 2
two_clients_on_an_unchanged_pr_poll_fingerprints_only_until_the_reconcile: left: (0, 1) right: (1, 1)
pending_checks_poll_every_15_seconds_and_a_finished_run_reads_once: left: (0, 1) right: (4, 1)
five_subscribed_prs_share_one_fingerprint_request_per_tick: left: [] right: [("a", [1, 2, 3, 4, 5])]
the_last_unsubscribe_stops_every_read: the phone keeps the poll going left: 0 right: 3
```

WebSocket level, with the source changes stashed:
`two_clients_subscribed_to_one_pull_request_share_one_lease_and_one_read` failed with
`one shared lease left: 2 right: 1`. It passes with the change.

Request counts after the change, observed in the tests (paused tokio clock, the read cache on it, default cadence):

| Scenario | Before (old loop) | After |
|---|---|---|
| 2 clients, unchanged open PR, 10.5 min | about 11 detail reads (inferred: 1 a minute), 0 fingerprints | 11 fingerprint requests, 2 detail reads (first paint + 10-min reconcile) |
| change on that PR | 1 read, then a read every minute | exactly 1 detail read for both clients |
| 5 subscribed PRs, 5.5 min | about 30 detail reads (inferred) | 6 fingerprint requests of 5 PRs each, 5 detail reads (first paint) |
| unsubscribe last client | 0 | 0 requests in the next 30 min, 0 leases |
| explicit refresh (`invalidate_pr`) | 1 read, then a read every minute | 1 forced read, 0 confirming rereads in the next 2.5 min |
| pending checks, 50 s then finished | reads bounded by the 60-s cache | 4 fingerprints, 0 reads; finished run: 1 read; then the 60-s cadence |
| merged PR, 30 min | 4 detail reads (observed red) | 4 fingerprints, 1 detail read |
| two credential identities | separate | separate groups, leases and reads (identity B is never painted from A's detail) |
| forge without fingerprints, 2 clients, 5.5 min | 6 reads | 6 reads, shared |

Gates, observed now on code commit 5ff1472b48 (rebased on `origin/goat2` 3487612095), Mac Studio, 1-min load 6-12:

- `scripts/disk-preflight.sh` -> ok (405 GB free, kache ready).
- `cargo fmt --check` -> pass. `cargo clippy -p goat2-host-ports -p goat2-host-forge -p goat2-host --all-targets -- -D warnings` -> pass.
- `cargo check -p goat2-host-core -p goat2-host --tests` -> pass.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ports` -> 122 + 1 passed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge` -> first run 460 passed, 3 failed. All three were
  `vcs_broadcaster` file-watcher tests timing out at 30 s with no update seen; that code is untouched by
  this change. Rerun of `vcs_broadcaster` alone: 13 passed. Rerun of the full crate: 463 passed, 0 failed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` -> 82 passed.
- `pnpm -r typecheck` -> pass. `pnpm check:ratchets` -> pass. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `cargo test -p goat2-host-forge --lib surface_polls` repeated 30 times -> 0 failures (paused clock, deterministic).
- Rebased again onto `origin/goat2` f96df04df1 (no `crates/`, `Cargo.toml` or `Cargo.lock` change since
  3487612095, so the Rust gates above still hold; code commit is now 921a93d162). Rerun on that head:
  `pnpm check:ratchets` -> pass, `pnpm -r typecheck` -> pass, discipline -> 0 findings.

NOT RUN: live GitHub point measurement (`rateLimit.cost` of the fingerprint batch and the detail read);
the account's budget is exhausted and the task forbids GraphQL through the CLI. Counts above are requests
in fakes, not points.
NOT RUN: web/phone client tests (no client code changed). Helper TS suite and `scripts/v1-lift.py --check`
(no helper change). Contracts bless (no contract change).

### Round 1 review fixes (2026-12-08)

Red first, observed now: the tests below were added before each fix and run against the unfixed code
(`RUST_TEST_THREADS=4 cargo test -p goat2-host-forge --lib surface_polls`).
P1-a and P1-b, the four new tests on 5e8cbdca47's code: 9 passed, 4 failed:

```
a_rotation_a_b_a_never_paints_one_identity_with_the_other_ones_held_detail:
  a subscriber joining as a is never painted with b's held detail  left: "b" right: "a"
a_rotation_before_the_first_read_never_leaves_the_other_identity_in_the_group:
  a subscriber joining as a is never painted with b's detail  left: "b" right: "a"
a_rotation_during_a_read_is_retried_under_the_new_identity_and_never_shared:
  a rotation mid-read is retried, never shown as an error: Failed("pull request read invalidated")
a_change_after_a_cached_read_is_never_hidden_behind_a_newer_baseline:
  a detail within 5 s: Elapsed(())   (the change stayed hidden behind the newer baseline)
```

P2, the two further tests on commit 53d25869dc (P1 fixed, reads still in one joined pass): 13 passed, 2 failed:

```
a_slow_read_never_holds_up_other_pull_requests: a detail within 5 s: Elapsed(())
the_last_unsubscribe_stops_waiting_on_a_fingerprint_request: a detail within 5 s: Elapsed(())
```

Green after the fixes: 15 passed; repeated 30 times, 0 failures (paused clock, deterministic).

## Open Gaps

1. Action results (`e1494ae25b` equivalent): publish a verified post-write detail to subscribers and skip the
   invalidation read. Needs a helper/host contract that returns a full detail or a safe patch. Today it costs 1 read per write, the same as before.
2. Measure the GraphQL points of a fingerprint batch versus one full detail read (with optional enrichments) under a budget,
   then retune the pending-check cadence (15 s fingerprint) if the batch costs more than expected.
3. Surface groups and the watch sweep / linked refresh (RL-C4) each fingerprint on their own schedules. A
   shared host fingerprint cache per credential identity could fold them into one request.
4. (Fixed in round 1, P1-b.) A change that lands in the 10 s before a surface opens is painted from the
   read cache first and read at the next fingerprint.
