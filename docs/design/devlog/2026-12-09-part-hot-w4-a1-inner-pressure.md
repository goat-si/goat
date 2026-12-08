# PART HOT W4 lane A1: `Inner.pressure` sub-struct

## Goal
Lane A1 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 14 Pressure fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `PressureState` owned by `core/host_pressure.rs`, with its 7 locks
private to that module. No behaviour change, no lock-order change, fence cluster (§1.3, §9) stays flat.

## Baseline
- Base `origin/goat2` `3f72576525` (A0 #4644 landed). `PART_HOT_W4_measure.py inner`: 156 fields, 61 Mutex/RwLock.

## Decisions
- `PressureState` (`pub(super)`, all fields private) in `core/host_pressure.rs`, built by `PressureState::new(&opts)`
  from `core/host_open.rs` with the same expressions and the same field order as the old literal.
- The Monitor field is renamed `pressure` -> `monitor` (it would otherwise read `inner.pressure.pressure`); the other 13
  names are kept.
- Callers outside the module: `core/host_background.rs` uses `refresh_events()` (clones the same `Arc<Notify>`) and
  `monitor()`; `core/commands.rs` `fleet()` calls the existing `Host::latest_fleet_reading()` (same lock, expect text, clone).
- `DiskOverflow` moves from `core/mod.rs` to `core/host_pressure.rs` unchanged.
- `core/disk_integration_tests.rs` is mounted from `host_pressure.rs` with `#[path]` (file not moved) so its reads of the
  now-private fields still compile; only the `.pressure` segment was added to its field paths.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a1_inner_pressure` | PART_HOT W4 lane A1 | PressureState sub-struct | code tip `5cf74406b9` (2026-12-09), Grok 4.7 review APPROVE |

## Verification Proofs
Observed on the code tip:
- `PART_HOT_W4_measure.py inner`: 143 fields (156 - 14 + 1), 54 Mutex/RwLock (61 - 7).
- `PART_HOT_W4_measure.py locks`: the 23 pairs on `Inner` are identical to base as a sorted set (only tie order printed
  differently); the 13 intra-Pressure pairs leave the list because the scan matches only `inner.<field>.lock()`. The same
  scan with whitespace allowed (rustfmt splits the new chains) gives the identical 21 Pressure pairs on base
  (`inner.<f>`) and on the branch (`inner.pressure.<f>`).
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1482 passed, 0 failed, 3 ignored (disk tests now under
  `core::host_pressure::disk_integration_tests`). `cargo test -p goat2-host --lib --locked`: 109 passed, 0 failed.
- `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (the change is platform-neutral moves).
