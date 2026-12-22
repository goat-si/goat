# CI: stop evicting the Windows release cache

## Goal

A nightly Windows release finds the dependency cache that `goat2` saved, so it does not build for two and a half
hours from nothing. Pull requests and self-hosted runners stop filling the repository's 10 GB Actions cache, and a
missing cache comes back without a person noticing first. Stable Windows releases still restore nothing.

## Baseline & Audit Evidence

Baseline `0c1f5486f3` (`origin/goat2`, 2026-12-22). Work class C4 (release workflow and a token with `actions: write`).

Reported (task brief, 2026-12-22)

- The repository held 10.35 GiB in 26 caches, and 21 of them belonged to merged or closed pull requests, mostly
  `v0-rust-*-lidge` entries of 460 to 533 MB each.

Observed

- Nightly `goat2-v0.1.0-nightly.20261222.1` (run 50949261563) logged `No cache found` on Windows x64. Building the host
  took 7266 s on x64 and 7130 s on arm64.
- Warm run 50753253468 saved both caches on `goat2` around 2026-12-21T09:16Z and 09:46Z. Runs 50850607824 (16:50Z) and
  50856951058 (17:22Z) the same day already logged `No cache found`.
- The environment part of the key is the same in the warm job and the release job (`06e4d0f8` for x64, `28d14010` for
  arm64). Only the lockfile part differs (`1e5c9672`, `8ca28eb0`, `525ac7aa`), and `rust-cache` falls back to the newest
  entry without that part. A lockfile change therefore costs a partial rebuild, and a missing entry costs a full one.
- #6982 (`82d50d2e69`, merged 2026-12-21T18:24Z) already keeps `Swatinem/rust-cache` and the xwin cache off self-hosted
  runners and pull requests, with `scripts/check-ci-cache-policy.test.ts` as its guard.
- At 07:00Z the cache list held 5 entries (1.7 GB), all on `goat2` and none for the Windows release. Warm run 50995515909
  was in progress.

Inferred from the workflows

- `goat2-release.yml` `desktop_other` can run on lidge, and there its pnpm and Go caches are still saved to GitHub on a
  `goat2` ref. Every other job that can run self-hosted already gates or disables them.
- `warm-windows-native-cache` runs only when a person dispatches it.

## Decisions

1. **Release workflow, lidge leg.** Gate the pnpm and Go caches in `desktop_other` on
   `runner.environment == 'github-hosted'`. `desktop_windows` gets the same text, because
   `signpath-workflows.test.ts` requires steps shared by the two jobs to be identical. The policy test then covers
   setup-node, setup-go and actions/cache in every job that can run self-hosted.
2. **`pr-cache-cleanup.yml`.** Runs on `pull_request_target: [closed]`, because a fork's `pull_request` run gets a read-only
   token whatever the permissions key says. The job checks nothing out, has `actions: write` only, reads the pull request
   number and nothing else from the event, and deletes by cache id after an exact match on `refs/pull/<number>/merge`.
3. **`windows-release-cache-refresh.yml`.** Every three hours a short hosted job reads the cache list and the recent warm
   runs, and dispatches `ci.yml` with `lane=warm-windows-native-cache` on `goat2` when one of these holds.
   - The x64 or arm64 entry is missing on `refs/heads/goat2`.
   - `rust-toolchain.toml` changed after the last successful warm run started.
   - `Cargo.lock` changed after the last successful warm run started, and that run is at least 3 days old.

   It does nothing while a warm run is queued or running, within 6 hours of the last one, or within 24 hours of one that
   did not succeed. It runs only while a nightly Windows leg would build natively, because only those legs restore this cache.
   - With `GOAT2_SIGNPATH_ENABLED` `on`, `goat2-windows-release.yml` builds natively when `GOAT2_WINDOWS_HOSTED_XBUILD` is `off`.
   - Otherwise `goat2-release.yml` builds natively when `LIDGE_RUNNERS` is not `on`.

   A test evaluates this condition against both workflows' own `HOST_PREBUILT` expressions for every setting.
   The warm job itself is unchanged, so its key still matches the release.
4. **No push trigger.** `Cargo.lock` changed about five times a day in the last week and a warm run uses more than three
   hours of Windows runner time. A push trigger would also miss evictions.

## Audit

- Plan audit, first attempt: no verdict, the reviewer hit a provider rate limit.
- Plan audit, second attempt (gpt-6.1-terra, high): FAIL with one P1. The refresh looked at `GOAT2_WINDOWS_HOSTED_XBUILD` alone
  and would have stayed off for native Windows legs in `goat2-release.yml`. Decision 3 now covers both routes.
- Plan audit, second round with the same reviewer: PASS, no findings.
- Diff review of `a70403141f` with the same reviewer: PASS with two P2 findings, both listed under Open Gaps and not fixed.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/ci-stop-lidge-cache-bloat-and-cleanup-pr-caches` | everything above | see the pull request |

## Verification Proofs

On the branch, before review:

- `node --test scripts/release/signpath-workflows.test.ts scripts/check-ci-cache-policy.test.ts .github/scripts/windows-release-cache.test.cjs`:
  32 of 32 pass, with `SHLVL=1` added to the test's bash children. Without that, 31 pass and the split cross-build test
  fails on this host, on the untouched base too: bash started by node with no `SHLVL` reads `~/.bashrc`, which puts the real
  `cargo` before the test's stub.
- Each new guard fails when its fix is reverted: the release workflow's old cache inputs, a refresh condition that looks at
  `GOAT2_WINDOWS_HOSTED_XBUILD` alone, and a cleanup without the exact ref match.
- actionlint 1.7.11 with shellcheck 0.10.0 on every workflow: no findings.
- `python3 scripts/ci-rust-tests.test.py` 9 of 9, `python3 scripts/ci-select-rust-crates.test.py` 41 of 41,
  `python3 scripts/check-workflow-pins.py` 20 files pinned.
- The refresh rules on live data, read-only: nothing at 07:00Z because run 50995515909 was in progress, and a warm run at
  06:58Z, before that run was started by hand.

NOT RUN: the two new workflows on GitHub. Both only start from the default branch, so they first run after the merge.

NOT RUN: a nightly release that restores a warm cache. No release checked here restored one, so the time saved is unknown.

## Open Gaps

- P2 from review: the refresh reads the newest 100 dispatched `ci.yml` runs on `goat2`. A warm run older than that window is
  not seen, which could start one extra warm run. On 2026-12-22 there were 94 such runs since 2026-12-06.
- P2 from review: the cache policy test finds self-hosted jobs by the text of `runs-on`, so it would miss a job that takes a
  self-hosted runner from its matrix. No workflow does that today.
- A run that is still going when its pull request closes can save a cache after the cleanup. GitHub drops it after 7 days
  without use.
- A pull request that changes the pnpm or Go lockfile still saves its own cache (about 600 MB for pnpm) until it closes.
- The refresh cannot see a key change that comes from neither `rust-toolchain.toml` nor `Cargo.lock`, such as new
  `RUSTFLAGS` in the release job. Dispatch `lane=warm-windows-native-cache` by hand after such a change.
- The cross-build cache (`GOAT2_WINDOWS_HOSTED_XBUILD` not `off`) still has no automatic refresh.
