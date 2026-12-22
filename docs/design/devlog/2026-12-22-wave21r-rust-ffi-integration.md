# Wave 21-R: shared Rust client rules and FFI for the native apps

## Goal

The native iOS and Android apps can take their thread, feed, composer, diff, usage, pull request, artifact, notes, bot and
pairing rules from the shared Rust client instead of writing them again in Swift and Kotlin. Nine lane branches land on
`goat2` as one squash. Calling the new exports from the app screens is later work.

## Baseline & Audit Evidence

Baseline `16bcaf115635` (`goat2`, 2026-12-22). Reported by the lanes: each branch passed its own review.

| Lane | Tip | Carries |
|---|---|---|
| R0 | `9f31a49402` | host FFI build scripts for macOS and JVM tests |
| R1 | `d6f8e8f9e3` | `history_backfill` replies, replay gap rule, model switch guard |
| R2 | `93ef1375f6` | composer links, turn labels, unfolded launches, ranking |
| R3 | `8267488b4d` | diff match flag and truncated loads, usage, turn detail |
| R4 | `b3d0d969f0` | typed feed items, reply filtering, usage limit recovery |
| R5 | `b0c02166b1` | thread card status, child kind, unavailable hosts |
| R6 | `64e43ca255` | `PullRequestSummary.watching`, pull request, issue and Git rules |
| R7 | `27ec86730d` | artifact, notes and bot session caches and outboxes |
| R8 | `2bab51847e` | dev and preview links, HTTPS Pen links, approval QR, thread prompts |

- Observed: no file is changed by more than one lane, and all nine merges were free of conflicts.
- Observed: no exported function or type name is defined twice in `crates/goat2-client-ffi/src`.
- Observed: after the merge the ratchet `rust-file-lines-over-1000` read 135 against its ceiling of 134.
  `composer_triggers.rs` had grown from 984 to 1040 lines in R2.

## Decisions

1. **Split the file and keep the ceiling** (integrator). `a4bb03400f` moves `serialize_composer_file_link` and its private
   helpers to `crates/goat2-client-core/src/composer_subagent/composer_file_links.rs`. The public path is unchanged.
2. **Merge commits on the branch, one squash on `goat2`** (owner). The lane history stays readable in the pull request.
3. **Leave `check-host` as it is** (integrator). See Open.
4. **Fix one older test that CI exposed** (integrator). `html_preview_file_access_follows_thread_runtime_mode` made its temp
   folder inside the checkout's `target/`, which does not exist when Cargo builds into another folder. The
   `PR Rust tests` job for the host crates failed on `9e74eb4756` for that reason. The test now creates the folder first.
   Observed: without `target/` it failed before the change and passes after it.

## Proofs

Observed on `a4bb03400f`, Linux, unless a line says otherwise. Later commits on the branch change only this entry and the
test in decision 4.

- `cargo test` for `goat2-client-wire`, `goat2-client-core`, `goat2-client-ffi`, `goat2-contracts`, `goat2-host-forge`,
  `goat2-host-mcp-dispatch` and `goat2-host-core`: 4454 passed, 10 failed. This run began on the merge tip `8e516965f4`, just before
  `a4bb03400f`. The same 10 tests fail on the untouched baseline on the same machine.
  - 8 `cloud_auth_ffi` tests need a umask that removes group write. With `umask 022`, `goat2-client-core` and
    `goat2-client-ffi` pass on `a4bb03400f`: 1193 passed, 0 failed.
  - 2 `headless_browser_host_tests` cannot open a tab on that machine. The cause was not confirmed. Both pass in CI.
- `cargo test -p goat2-host --test pr_card_state --test forge_wiring --test remote_panels`: 124 passed, 0 failed.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check` and `pnpm -r typecheck`: clean.
- `test-kotlin-ffi.sh --fetch-kotlinc`: 647 checks, 0 failures. The contracts drift test passed.
- `check-discipline.ts`: 0 findings. `check-ratchets.ts`: passed.
- Reported by a macOS task: `build-goat-pen-rs.sh ios` and `check-macos` passed.
- Independent review of `a4bb03400f`: PASS, no P0 or P1.

## Open

- The PR Evidence check needs an iOS Simulator capture from the final head, because R0 changes scripts under
  `apps/mobile/modules/`. The capture belongs in the pull request description.
- The review counted 55 new exports that neither native app calls yet.
- `build-goat-pen-rs.sh check-host` fails on macOS (reported by a macOS task). Its Swift source list leaves out
  `GoatPenFramePipeline.swift`. The baseline script has the same list, so the omission is older than this work.
- P3 from the review: the pairing parser accepts a custom port on HTTPS Pen links
  (`crates/goat2-client-ffi/src/pen_pairing_ffi/link_parser.rs:559` at `a4bb03400f`), while the deep link parser refuses it
  (`crates/goat2-client-core/src/links/parser.rs:335`).
- NOT RUN: the full CI suite (`lane=full`) and a source comparison with GOAT 1.
