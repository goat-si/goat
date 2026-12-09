# PART_HOT W3-2: split goat2-host-service updater, host_prepare, launchd and windows

## Goal
Bring the four largest production files in `crates/goat2-host-service/src` under 1,000 lines as
private submodules, with no behavior change, every public and crate item at its old path, the same
tracing targets and the same test names.

## Baseline & Audit Evidence
Baseline `origin/goat2` aa346531bc (the split was made on 90f815bf78; the rebase was clean and no
commit in between touched this crate). Observed production sizes: `service/updater.rs` 2,104 (3,082
with tests), `ssh/host_prepare.rs` 2,082 (3,009), `service/launchd.rs` 1,376 of which 1,148 sit in
the macOS-only `manager` module (2,654), `service/windows.rs` 1,266 (3,120). Observed:
`scripts/lib/os-side-effect-allowlist.ts` names `service/launchd.rs` (OS-BACKGROUND, cap 2); the
`LaunchAgents` match stays in that file. `host_prepare.rs` has an `include_str!` and three
`#[path]` modules; `updater.rs` has one `#[path]` test module.

## Decisions
- Each file stays its module root and its submodules go in a same-named folder (the layout
  `service.rs` and `fleet_updater.rs` already use), so the `#[path]` modules and the
  `include_str!` resolve unchanged.
- `updater/`: `atomic.rs` (swap, rollback guard, receipt), `version.rs` (semver and field
  checks), `files.rs` (no-follow open, staging, backups, stale `.old` cleanup), `cli.rs`
  (signed-update arguments, keyring loading, CLI entry points). The Windows-only
  `replace_active_executable_via_rename_aside` group stays in the root.
- `host_prepare/`: `checks.rs`, `run.rs`, `remote.rs`. The run-state structs stay in the root.
- `launchd.rs` keeps the parser and its tests; `#[cfg(target_os = "macos")] mod manager` moved to
  `launchd/manager.rs` with `manager/context.rs` (`impl Context`) and `manager/update.rs`.
- `windows/`: `context.rs` (`impl Context`) and `update.rs`.
- Every submodule starts with `use super::*;`, so moved code sees the root's imports, including
  trait and `as _` imports, under every cfg. Moved private items and inherent methods are
  `pub(super)` (same reach); `pub` and `pub(crate)` items are re-exported at the old path;
  `super::` paths in moved code became `crate::service::`, `crate::ssh::` or
  `crate::service::launchd::`. Structs with private fields stayed in the roots.
- The three moved `tracing::warn!` calls carry `target: "goat2_host_service::service::updater"`.
- The four inline `mod tests` blocks moved whole into `tests.rs` files, so test paths are
  unchanged (test files are outside the 1,000-line ratchet). One moved
  `#[allow(clippy::too_many_arguments)]` got a `discipline-allow` reason. `scripts/ratchets.json`
  untouched.

## Resulting sizes (production files)
| File | Lines |
|---|---|
| `service/updater.rs` / `atomic.rs` / `version.rs` / `files.rs` / `cli.rs` | 445 / 334 / 318 / 354 / 719 |
| `ssh/host_prepare.rs` / `checks.rs` / `run.rs` / `remote.rs` | 511 / 411 / 468 / 723 |
| `service/launchd.rs` / `manager.rs` / `manager/context.rs` / `manager/update.rs` | 233 / 259 / 372 / 514 |
| `service/windows.rs` / `context.rs` / `update.rs` | 243 / 552 / 491 |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-service | W3-2 lane | this split | 3d0f24cb72 code, tip carries this entry (2026-12-10) |

## Verification Proofs
On 3d0f24cb72, Linux (observed): `cargo test -p goat2-host-service` 608 passed, 0 failed, 1 ignored;
`-- --list` gives the same 609 test names as the baseline; `cargo clippy -p goat2-host-service
--tests -- -D warnings`, `cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`,
`pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems) and
`node scripts/check-discipline.ts <merge-base> HEAD` (0 findings) pass. A whitespace-blind line
comparison against the four original files showed only visibility, path, log-target, module and
re-export lines, file headers and rustfmt line joins; string literals are byte-identical.
On 3d0f24cb72, macOS aarch64 (reported by a child run on a mesh host): check `--all-targets --locked`,
clippy `--tests -D warnings` and `cargo test -p goat2-host-service` exit 0 (573 passed, 0 failed, 1
ignored; the macOS-only launchd manager compiled and its tests ran); the test lists of 3d0f24cb72 and
aa346531bc are the same 574 names.
On 3d0f24cb72, Windows x86_64 (reported, same kind of run): check `--all-targets --locked`, clippy
`--tests -D warnings` and `cargo test -p goat2-host-service` exit 0 (403 passed, 0 failed, 1 ignored),
no warnings.
Review (reported, Codex gpt-6.1-terra xhigh): C-Gate PASS on 3d0f24cb72, no P0/P1/P2/P3; it read the
macOS and Windows-only paths statically.

## Open Gaps
- NOT RUN: full CI (`scripts/ci-full.sh`); the test-name comparison on Windows (done on Linux and
  macOS).
