# host-core Wave B: appearance sanitizer, project scripts and sandbox out of goat2-host-core

## Goal
Cut `host-core-src-lines` by at least 3,000 lines and `rust-file-lines-over-1000` by at least 2 without any
behavior change, so feature PRs stop hitting the host-core line ceiling. Scope: `goat2-host-core/src/appearance/`,
`goat2-host-core/src/projects/`, their destination crates and `scripts/ratchets.json`.

## Baseline & Audit Evidence
Baseline `fff2ea78904` (2026-12-09). Observed with `pnpm check:ratchets` and `wc -l` on that commit:

- `crates/goat2-host-core/src/appearance/sanitizer.rs`: 3,153 lines (2,871 production), depends only on
  `goat2_contracts` and std.
- `crates/goat2-host-core/src/projects/scripts.rs`: 1,698 lines; about 1,150 lines (the `ProjectScripts`
  registry, the observed-checks ledger, `run_shell_script`) never touch `Host`; the rest is `impl Host` glue.
- That host-free half reads `crate::sandbox` throughout (config, temp dir, policy, sandboxed command, launch wait).
  `crates/goat2-host-core/src/sandbox.rs` (1,163 lines, 772 production) had no other caller in host-core; its only
  host-core dependency was `crate::config::home_dir`, a re-export of `goat2_host_service::config::home_dir`.

## Decisions
- The sanitizer goes to `goat2-host-kit` (layer 1, already depends on goat2-contracts) as
  `appearance_sanitizer/`, split into `mod`, `lexical`, `stylesheet`, `properties`, `selectors`,
  `contrast`, `color` and `tests` (largest file 676 lines). Private items became `pub(super)`; host-core keeps a
  one-line re-export at `appearance/sanitizer.rs`.
- The sandbox moves to `goat2-host-projects` (layer 3) with the scripts, because the scripts cannot move without it
  and nothing else in host-core uses it. This file sits outside the listed Wave B folders; no other wave claims it.
  host-core keeps a re-export at `sandbox.rs` and drops its direct `goat2-sandbox` dependency.
- The host-free half of `scripts.rs` moves to `goat2-host-projects/src/projects/scripts/` (`mod`, `ledger`,
  `runner`). The methods and items the host-core glue calls became `pub`; the glue's inline settle dedupe on the
  private `settle_action_run_at` field became `ProjectScripts::begin_settle_actions` with the same lock scope.
  `wait_exited_unreaped` is gated on a new `test-support` feature that host-core enables in dev-dependencies.
- Only the three ratchets this slice moved are lowered; other lowerable ratchets belong to other lanes.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hostcore_wave_b` | host-core Wave B | this entry | see the PR (2026-12-09) |

## Verification Proofs
On the branch tip, Linux:

- `pnpm check:ratchets` on the tip (after merging `origin/goat2` `d04009cf6b`): host-core-src-lines 165,331,
  rust-file-lines-over-1000 227 (was 230), host-core-internal-deps 35 (was 36), crate-layer-violations 0/0; the
  ceilings in `scripts/ratchets.json` are locked at those numbers. This slice removes 4,754 production lines (170,313
  to 165,559 on `fff2ea78904`); the merged count includes 85 lines #4818 added to host-core.
- `cargo check --workspace --all-targets`: exit 0, no warnings.
- `cargo clippy -p goat2-host-kit -p goat2-host-projects -p goat2-host-core --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all --check`: exit 0.
- `cargo test -p goat2-host-kit --lib appearance_sanitizer`: 9 passed. `cargo test -p goat2-host-projects`: 132
  passed, 1 ignored (pre-existing `#[ignore]` in `projects/tests.rs`). `cargo test -p goat2-host-core --lib --
  appearance projects sandbox`: 37 passed. `cargo test -p goat2-host --test project_script_sandbox --test
  sandbox_launch`: 5 and 6 passed.
- `node scripts/check-discipline.ts fff2ea78904 HEAD`: 0 findings. `python3 scripts/v1-lift.py --check`: 0 problems.
- A-Gate review (codex xai/grok-4.7, xhigh): PASS, no P0/P1.

NOT RUN: macOS and Windows builds of the moved code (CI fast gate is Linux; the full suite runs per batch).
NOT RUN: the full `goat2-host-core` and `goat2-host` test suites (targeted filters above only).

## Open Gaps
- Post-merge: the next full CI batch covers macOS and Windows for the moved `cfg(unix)` / `cfg(windows)` code.

