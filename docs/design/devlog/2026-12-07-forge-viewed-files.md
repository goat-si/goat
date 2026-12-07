# GitHub viewed files

## Goal
Show the signed-in viewer's file review state in the PR Code tab, and allow changing it.

## Baseline & audit
Baseline `3f75fd7da48bb992bd016738c014a78d9147dfa8`. The vendored GitHub provider supplies `getFilesViewed` and `setFilesViewed` with paginated GraphQL and distinct dismissed state. The existing limit is five pages and also applies to file statistics.

## Decisions
The lane lead approved retaining the five-page limit and surfacing truncation. Unknown files beyond the limit must not be treated as unviewed.

## Active branch
`goat2_forge_gh07a_viewed_read`: read, presentation and count. Write follows on `goat2_forge_gh07b_viewed_write`.

## Verification
Before implementation, `node --test --test-name-pattern='viewed files wire' apps/forge-helper/test/pr-reads.test.ts` failed because the RPC did not exist. After the helper change, `node --test apps/forge-helper/test/pr-reads.test.ts` passed 6 tests. The focused Code browser test failed before the UI change on a missing count and passed after it; its selector was updated to match the containing toolbar text. The Rust helper unit regression failed to compile before its new operation was added. The host WebSocket regression failed on the baseline with `bad_frame` and passed after routing was added. The screen test passes nine tests, including the capability gate and folded viewed file. The synthetic GitHub transport test confirms five credential-bound pages, dismissed state and truncation. `pnpm -r typecheck`, `pnpm check:ratchets` and `cargo fmt --check` passed. The Playwright demo screenshot passed.

`cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-core -p goat2-host-peer -p goat2-host-ports -p goat2-host-ws -p goat2-host --all-targets -- -D warnings` passed. The first `cargo test -p goat2-host-forge -p goat2-contracts` run passed the contracts suite but had 303 passed and two VCS filesystem watcher timeouts in host-forge; each failed test passed once in isolation. A fresh `cargo test -p goat2-host-forge` rerun passed all 305 tests. The first full `cargo test -p goat2-host --test forge_wiring` run had 62 passed and one VCS status stream timeout. The failing `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` test reproduced the same 30-second status/branch stream timeout on two isolated retries; the focused viewed-files host handler passed. The full host wiring gate remains red. NOT RUN at the 07a checkpoint: another full host wiring run while its isolated failure persists; the write branch and its tests.

## Open gaps
Finish routing, generated contracts, live host and screen verification, screenshot and write branch before delivery.

## Review follow-up
The lead reported approval with two P2s. The Code tab now gates the read on the host advertising `pull_request_viewed_files`; the old-host browser test failed before the fix and passes after it. GitHub read validation now uses the vendored query and state mapper directly through the credential-bound GraphQL service so null connections and invalid continuation cursors fail closed; a fake-transport regression failed before the fix and passes after it. The five-page limit stays unchanged.

The workspace typecheck found the advertised read missing from the `PrActionMethod` type union; the follow-up adds it.

## Write branch
`goat2_forge_gh07b_viewed_write` stacks on `e16e88ff4d`. Host admission requires the host viewed-files capability but not comment permission. The GitHub adapter checks that the path appears in its bounded PR files read before sending one non-replayed vendored mutation; a path outside the first five pages is conservatively refused. The web toggle updates optimistically and restores the previous state on failure; an unknown outcome disables further toggles until refresh and raises an uncertainty toast.

Before implementation, the helper mutation test failed because no mutation was sent; the host-handler test rejected the unknown frame; the browser test found a disabled checkbox. After implementation, the helper fake transport covers mark, unmark, admission, and no-replay; the unknown-outcome wire test and read-only viewer host handler pass; browser tests cover rollback and uncertainty. The demo Playwright test clicked the toggle and captured the updated count.

NOT RUN: the full host wiring suite on this branch; its VCS status watcher failure on this machine is known to the lead, who requested that this slice not chase it. `cargo test -p goat2-host-forge` passed 306 tests. `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-core -p goat2-host-peer -p goat2-host-ports -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`, `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, the 12-test Code browser suite, both touched helper test files, the focused WebSocket write test, and the demo Playwright screenshot passed. The first full contracts run failed its canonical root count because the new input fixture was not registered; after adding the fixture and loader/decoder entries, `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` and the complete `cargo test -p goat2-contracts` run passed. Contracts Clippy and contracts-rs typecheck were rerun after regeneration and passed. The worktree target measured 16 GB (above the 15 GB lane budget); cache management is left to the owner.

## 07b review follow-up
The lead reported approval with two P2s and one P3. Viewed-file write state now lives with the detail surface, keyed by PR scope and account, so a pending or unknown write survives switching away from Code. An unknown outcome increments a read epoch and unlocks only when a successful read started afterward returns. Viewed-file reads bypass the host cache and older in-flight reads, so that recovery read is fresh. The two browser ordering regressions and the host cache regression failed before the fix and passed afterward; an additional host test verifies that concurrent reads do not coalesce. The GitHub fake transport checks exact aliased node ID, path, and viewed variables, and refuses a sixth-page path without mutation.

The lift manifest records the adapted Code tab hash on each branch. After merging the then-current integration branch into 07a and restacking 07b, `python3 scripts/v1-lift.py --check` reported 0 problems on both. The integration merge required regenerating combined contracts and increasing the root count to include both independently added types; the generated-contract suite passed.

NOT RUN: full 07b host wiring suite; the lead is separately investigating the previously recorded VCS watcher timeout on this machine.

Verification after the combined merge: `python3 scripts/v1-lift.py --check` passed with 0 problems; `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests; `cargo test -p goat2-contracts --test roundtrip` passed 43 tests; `cargo test -p goat2-host-forge` passed 325 tests; the focused host viewed-write test passed; `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`, `cargo fmt --check`, `pnpm -r typecheck`, `pnpm check:ratchets`, all 14 Code browser tests, all 37 fake GitHub tests, and the demo Playwright screenshot test passed. The first pre-fix host fresh-read regression failed with one backend read instead of two.
