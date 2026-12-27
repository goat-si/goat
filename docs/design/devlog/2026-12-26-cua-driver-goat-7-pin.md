# CUA driver goat.7 pin and goat.6/goat.7 contract wiring

## Goal

Pin `cua-driver-rs-v0.79.2-goat.7` for the stable release and carry its
sheet, refusal and window-identity semantics through GOAT 2.

## Base and release evidence

- The lane started at `9c4a181538e9acfb5b6199755703c6898a3568af` and was
  aligned to the current `origin/goat2` tip `1dd6c5b8b84d1ec87bbe4957b715164385850e26`
  before delivery. No host-core source or ceiling changes were made.
- Release tag `cua-driver-rs-v0.79.2-goat.7` uses source commit
  `c43afaa1323d9538b3e507ab8604fc6137b5732b`.
- Successful source workflow run `51897099968` built the release assets.
- `sha256sum -c SHA256SUMS` returned `OK` for all six published entries,
  including the five platform archives and the license-source archive.
- The real provenance check returned exit 0 with the pinned source digest, tag
  ref and signer workflow. The host-selected GitHub CLI fallback was
  SHA-256-verified by `scripts/release/ensure-gh.sh`.

## Changes

- Refreshed the vendored contract from the goat.7 source tag. The new contract
  adds `acts_on_window_id`, `attached_sheet` and their invariants.
- Updated the host pin, fetch script, lockfile, active-pin comments and parity
  documentation with the five release hashes.
- Added Tier 2 handling and guidance for `panel_key_not_bound` and `user_busy`.
- Validated goat.7 sheet-aware `bring_to_front` replies after explicit
  `effect: "confirmed"`, including requested-parent versus requested-sheet
  focus and XPC sheet PIDs. A parent with a different active sheet does not
  receive a parent keyboard lease.
- Preserved sheet and window identity fields through the screen cell reply
  envelope and documented the behavior in errors and macOS playbooks.
- Added focused tests for malformed sheet replies, refusal guidance, contract
  round-trips and screen reply preservation.

## Plan and audit

- PABCD plan unit `h-pin-bump` entered C after formal P and A entry. Two independent
  Code Review rounds ran with `antigravity / gemini-4-neon` at high thought level.
  Round 2 found three P1 blockers. They were fixed in the final working tree. A
  third review round was not run because repository discipline caps review rounds at two.
- Architect consultation and reflection used the same task thread. The
  independent Plan Audit found P1 gaps in two rounds. All findings were folded
  into the plan before implementation. The A→B transition used a justified
  near-pass because the repository caps review rounds at two.
- `crates/goat2-host-core` and `scripts/ratchets.json` were not changed.
  `docs/structure/*` was also left untouched because PART1 reserves those
  owner-maintained files.

## Verification evidence so far

- PASS `scripts/disk-preflight.sh`.
- PASS `cargo fmt --all -- --check`.
- PASS `cargo clippy -p goat2-host-cua -p goat2-host-screen -p goat2-host-skills --all-targets --locked -- -D warnings`.
- PASS focused goat.7 host-CUA sheet validation and refusal-routing tests.
- PASS focused host-screen sheet and window-identity propagation test.
- PASS `cargo test --manifest-path vendor/cua-driver-contract/Cargo.toml --target-dir target`, with 122 unit tests and 4 integration tests passing. The generated standalone vendor lockfile was removed afterward.
- PASS `bash scripts/test-fetch-cua-driver.sh`.
- PASS `node --test scripts/release/cua-artifacts.test.ts`, 6 tests.
- PASS `node --test scripts/release/verify-release-artifacts.test.ts`, 10 tests.
- PASS `node scripts/check-discipline.ts origin/goat2 HEAD` with 0 findings.
- PASS `python3 scripts/check-layers.py --manifests`.
- PASS `cargo test -p goat2-host-cua --locked goat7_`, 3 focused tests.
- PASS `cargo test -p goat2-host-screen --locked format_app_reply_preserves_goat7_sheet_and_window_identity_metadata`.
- PASS `node --test scripts/release/*.test.ts`, 390 tests with 381 passing and 9 platform-skipped.
- PASS final `node --test scripts/release/*.test.ts`, 407 tests with 398 passing and 9 platform-skipped.
- PASS `cargo check --workspace --all-targets --locked --features goat2-host/semantic-onnx-dynamic` on the current base.
- PASS final touched-crate clippy with `-D warnings`.
- PASS focused lease, refusal, batch metadata and host-screen tests after the Round 2 fixes.
- PASS `cd <release-evidence> && sha256sum -c SHA256SUMS`, all six published assets.
- PASS `scripts/disk-preflight.sh` on the lane host with 649 GB free.
- FAIL inherited `pnpm check:ratchets` because `host-core-src-lines` is 88,070 against an 88,000 ceiling on the current base. No host-core source or ceiling was changed.
- NOT RUN: external macOS live sheet acceptance. This Linux lane requires an allowed macOS lane to prove the pinned driver with a real or synthetic Open/Save sheet, `user_busy`, `panel_key_not_bound`, sheet-aware `bringToFront`, and `acts_on_window_id`.
- NOT RUN: full host-CUA and host-screen suites to a fresh zero-failure completion. Direct Linux execution reached the fake-driver/browser portion and hit known headless fixture timeouts, including the pre-existing `foreign_input_tests` fixture issue being fixed in parallel. The focused new tests pass.

## Delivery

## Follow-up: activation replies without a code

- CI `lane=full` run `51928217199` (macOS lint & tests) failed 12 `goat2-host-cua` tests and then hung for
  50 minutes in `a_restore_during_a_placement_wins`. It reproduced on every run at `82d78a06ff`.
- Cause: `sanitize_bring_to_front_envelope` turned `effect: "confirmed"` with `activated: true` into
  `unverifiable` when the reply had no `code`. No foreground lease was granted, `stage_place` answered
  `not_held` before its first helper read, and the test waited for a read that never started. The locks and
  the wakeups in `stage_place` and `stage_restore` were correct.
- Reach: the goat.7 macOS driver sends a verified code with every activation, so its replies were judged
  correctly. The rejected reply shape comes from the fake drivers in the tests.
- Fix: a reply without a code stands on its explicit confirmed effect, and must not carry another status, pid
  or window. A code that is present must still be a verified one. The placement test now fails at once when
  the placement ends before its first read.
- PASS on macOS: `cargo test --locked -p goat2-host-cua --lib`, 1268 passed, 0 failed, 7 ignored.
- PASS on macOS: the placement test and its eight siblings, 100 runs each at 1 and at 8 test threads.
- NOT RUN: the live goat.7 driver on macOS, Windows or Linux.

## Delivery of the pin

The final section will add the independent code-review verdict, exact final
head, PR URL and any remaining `NOT RUN:` lines before the lane reports DONE.
