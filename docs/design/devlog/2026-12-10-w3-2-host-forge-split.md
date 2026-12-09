# PART_HOT W3-2: goat2-host-forge files under 1,000 lines

## Goal

Every production file in `crates/goat2-host-forge/src` drops to 1,000 lines or fewer with zero behavior change,
no new public API, unchanged public and crate paths, unchanged log targets and unchanged test names.

## Baseline & Audit Evidence

- Baseline goat2 `4b375345d6b`, rebased onto `f521c5a6968` (no host-forge changes in between). Observed (`wc -l`,
  production files as the ratchet counts them): `forge/git_actions.rs` 2,911, `forge/mod.rs` 1,613,
  `forge/pr_writes.rs` 1,534, `forge/protocol.rs` 1,064 (inline test module from line 770),
  `forge/vcs_broadcaster.rs` 1,013. Every other production file was already under 1,000.
- None of the five files logs through `tracing`, so no log target moves.
- `run_stacked_action_with_text_options` was a single 1,280-line function, so moving whole items could not bring
  `git_actions.rs` under the limit.

## Decisions

- `git_actions.rs` (948): the stacked action moves to `git_actions/stacked.rs` (orchestrator and push step) with
  children `stacked/admission.rs` (every pre-mutation check, returns the resolved plan), `stacked/commit.rs` and
  `stacked/pr.rs`. Branch operations move to `git_actions/branches.rs`. The parent re-exports every moved `pub` and
  `pub(crate)` function at its old path.
- Splitting the function needed three mechanical rewrites with identical behavior: the six-argument `fail` closure
  became `StackedSteps::fail` (and `fail_with(error, true)` for the one call that passed a literal `true`), the step
  locals became fields of `StackedSteps`, and the `ensure_action_started` closure became `ActionStart::ensure`. All 28
  failure sites were rewritten; event, command and snapshot order is unchanged.
- `mod.rs` (986): the `ForgeService` read pipeline (`read_operation`, `admit`, `make_read`, `finish`, `Admission`,
  `ReadGuard`) moves to `forge/read_flight.rs`.
- `pr_writes.rs` (907): input and response validation moves to `pr_writes_validation.rs`; authorization and default
  merge method selection to `pr_writes_authorization.rs` (sibling files, as for `pr_checkout_*.rs`).
- `protocol.rs` (772): the inline `public_conversion_tests` module becomes `protocol_public_conversion_tests.rs`.
- `vcs_broadcaster.rs` (899): the initial status and branch loaders move to `vcs_broadcaster/initial_load.rs`.
- Moved private items are `pub(super)` only where the old parent calls them, so nothing is visible outside its old
  module that was not before. A whitespace-insensitive line comparison against the baseline shows only module
  declarations, re-exports, file headers, `impl` headers, `pub(super)`, the rewrites above and rustfmt rewraps.
- Largest new file: `git_actions/branches.rs` (671). `scripts/ratchets.json` is left untouched so concurrent W3-2
  lanes do not conflict.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-host-forge-split` | PART_HOT W3-2 lane | the five splits | `c63eab01367` code (2026-12-10) |

## Verification Proofs

On the PR head (code `c63eab01367`; the last commit only adds this entry), Linux, observed:

- `cargo test -p goat2-host-forge --locked`: 482 passed, 0 failed. The `--list --include-ignored` output is
  identical to the baseline (482 test names).
- `cargo clippy -p goat2-host-forge --tests --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`,
  `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` and
  `node scripts/check-discipline.ts origin/goat2 HEAD`: all pass.
- C-Gate review (Codex `gpt-6.1-terra`, xhigh) on `c63eab01367`: PASS, no P0/P1/P2/P3. It checked admission, event
  and command order, the mutated flag, step snapshots, the pushed head and the result action against the baseline,
  plus visibility, cfg and test boundaries.

NOT RUN: macOS and Windows builds (no cfg gates moved; fast CI covers Linux).

## Open Gaps

- Test files over 1,000 lines remain (`forge/tests.rs`, `forge/pr_writes_tests.rs`, `forge/pr_checkout_tests.rs`,
  `git_actions/text_action_tests.rs`, `helper/credential_writer_tests.rs`, `forge/github_app_tests.rs`).
- Lowering `rust-file-lines-over-1000` in `scripts/ratchets.json` is left to the ratchet owner.
