# PART_HOT W3-2: split goat2-host-device device/mod.rs

## Goal
Split the largest production Rust file over 1000 lines in `crates/goat2-host-device/src` into cohesive
private submodules of at most 1000 lines each, with no behaviour change and no public path change.

## Baseline & Audit Evidence
- Baseline `origin/goat2` at `9fa5b7b2a7c`, moved to `06ec1678e74` before commit; the commits in between
  do not touch `crates/goat2-host-device` (observed with `git diff --stat`).
- Largest files over 1000 lines in the crate: `physical_ios/tests.rs` (4122, a test file) and
  `device/mod.rs` (4062, production). `device/mod.rs` held one 3330-line `impl DeviceService` block.
- No open PR against `goat2` touches `device/mod.rs` (observed with `gh pr list`).
- `docs/PROVENANCE.md` cites `device/mod.rs` by path only, so the file stays the parent module.

## Decisions
- The `impl DeviceService` body moved by line range into six private child modules, each
  `use super::*; impl DeviceService { ... }`: `service_build` (constructors), `service_state`
  (watchers, leases, published state, aliases), `service_physical_ios` (physical iOS policy and tokens),
  `service_control` (pause/resume, Android control grants), `service_sessions` (readiness, list,
  configure, open/close), `service_ops` (shutdown, erase, actions, screenshots, agent targets, release).
- Types, constants and free helpers stay in `mod.rs`, so every `super::` path used by the existing
  test modules still resolves.
- The only text change: private impl methods became `pub(super)`, which from `device::service_*`
  is the `device` subtree, the same reach they had as private methods of `device`. `pub` and
  `pub(crate)` methods are unchanged. rustfmt rewrapped six signatures that grew past the width
  (line breaks plus trailing commas; no token otherwise changed).
- A script asserted every original body line landed exactly once; the A-Gate reviewer
  (codex gpt-6.1-terra, xhigh) independently reconstructed the file and found no P0/P1.
- `scripts/ratchets.json` is left untouched.

Sizes after the split: `mod.rs` 740, `service_build` 272, `service_state` 600,
`service_physical_ios` 380, `service_control` 704, `service_sessions` 712, `service_ops` 707 lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-host-device-split` | W3-2 lane | device/mod.rs split | see PR (2026-12-10) |

## Verification Proofs
On the split tree (observed 2026-12-10):
- `cargo test -p goat2-host-device` -> 295 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-host-device --tests -- -D warnings` -> clean.
- `cargo check -p goat2-host-device --all-targets --no-default-features` -> clean (`native-rust-ios` off).
- `cargo fmt --all --check` -> ok.
- `cargo check --workspace --all-targets --locked` -> ok, 0 warnings.
- `pnpm check:ratchets` -> pass; `rust-file-lines-over-1000` 214 / 216.
- `python3 scripts/v1-lift.py --check` -> 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- A-Gate and C-Gate (codex gpt-6.1-terra, xhigh): no P0/P1; the fmt P2 and a devlog wording P3 were fixed.

## Open Gaps
None for this slice.
