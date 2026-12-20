# Pi Pre-Turn Compaction Readiness & Keychain Duplicate-Item Backoff

## Goal

Ship two disjoint, zero-conflict P1 resilience upgrades in Rust with strict clean-room discipline and zero UI changes:

1. **Pi Engine Pre-Compaction Readiness & Failure Latch** (`crates/goat2-engine-sdk/src/pi/`): automatically trigger bounded pre-turn compaction at `>= 85%` context window occupancy before starting a normal turn, respecting user opt-outs, deduplicating concurrent pre-compactions per session, honoring P0-01.8 `SendGate`, and latching unsupported CLI/RPC versions per provider instance so older versions degrade silently to normal turns.
2. **macOS Keychain `errSecDuplicateItem` (`-25299`) Bounded Backoff & Atomic Update Fallback** (`crates/goat2-host-kit/src/keychain_write.rs`): provide a cross-platform testable sync and async Keychain write coordinator with immediate `add -> update` fallback on duplicate-item contention, bounded exponential backoff with capped jitter on transient contention/delete races, and immediate fail-closed propagation on permanent OS errors.

## Baseline & Audit Evidence

- **Baseline commit**: `origin/goat2` @ `a80e8006e` (observed 2026-12-20).
- **Repository layout verification** (observed now via file inspection and `rg`):
  - Pi-family driver (`PiFactory`, `PiSession`, `PiProfile::{Pi, Omo, Mhc}`, `Translator`, RPC pump/engine) resides in `crates/goat2-engine-sdk/src/pi/` (layer 0); there is no separate `crates/goat2-engine-pi` crate on `origin/goat2`.
  - No Rust crate in `crates/` currently invokes macOS `SecItemAdd`, `SecItemUpdate`, `keyring`, or `/usr/bin/security` directly; host secrets use owner-only `0600` files (`crates/goat2-host-secrets/src/store.rs`, `crates/goat2-host-secrets/src/mcp_oauth_store.rs` with injected `GOAT2_KEYCHAIN_MASTER_KEY_HEX`) and `docs/design/os-side-effects.md` rule `OS-KEYCHAIN` ratchets raw Keychain read/CLI APIs. `crates/goat2-host-kit` (layer 1) is the shared host resilience kit (`backoff.rs`, `durable_fs.rs`, `auth/`).
- **A-Gate audit** (reported by independent Neon high reviewer `thr_0ce7d88e29af08e3cc513459080e28b8`, 2026-12-20): returned `REVISE` with 3 P0 and 5 P1 findings, all resolved before Phase B:
  - P0-1: Use production `Connection::call_gated_until` (with `WriteCancel` drop guard) and `Connection::call_bounded` instead of `#[cfg(test)]` `call_gated`; propagate `CallError::SendRefused` as `TurnStartResult::Declined` with zero bytes written.
  - P0-2: Derive `PreCompactionPolicy` from raw `spec.launch()` args/env *before* `crates/goat2-engine-sdk/src/pi/session/factory.rs` strips `GOAT_*` from the child process environment.
  - P0-3: Track session-scoped `latest_used_tokens` + `compaction_generation` on `Translator`, mutate `Translator::stats_usage(&mut self, ...)`, and handle runless `compaction_end` in `crates/goat2-engine-sdk/src/pi/session/pump.rs` without emitting turn-scoped items so pre-compaction never enters a stale-usage loop.
  - P1-1..P1-5: Skip pre-compaction while `state.wake.is_some()` or `state.exited` without holding `self.shared` across `.await`; add `--no-auto-compact` and `--disable-auto-compact` to `LAUNCH_FLAG_OPTIONS` in `crates/goat2-engine-sdk/src/pi/mod.rs`; use `u128` threshold math and discard raw Pi error text; keep `ERR_SEC_ITEM_NOT_FOUND` (`-25300`) retryable only in the `Update` phase and make `parse_os_status_from_text` immune to hyphenated non-status tokens; obey `OS-KEYCHAIN` and `check-discipline` ratchets.

## Decisions

- **Placement (Item 1)**: Added `crates/goat2-engine-sdk/src/pi/pre_compaction.rs` (396L) + `crates/goat2-engine-sdk/src/pi/pre_compaction_tests.rs` (564L) + `crates/goat2-engine-sdk/tests/pi_pre_compaction.rs` (371L), wired into `PiFactory` (shared `Arc<PreCompactionCoordinator>` for per-instance latching), `PiSession::start_turn_gated`, `Translator`, and `pump.rs`.
- **Placement (Item 2)**: Added `crates/goat2-host-kit/src/keychain_write.rs` (631L) + `crates/goat2-host-kit/src/keychain_write_tests.rs` (398L), exported from `crates/goat2-host-kit/src/lib.rs`. Kept pure, safe, cross-platform Rust with zero untested `#[cfg(target_os = "macos")]` FFI, zero new dependencies in `Cargo.lock`, and zero `OS-KEYCHAIN` ratchet regressions.
- **Guardrails honored**: `crates/goat2-host/` untouched (`+0L`), `crates/goat2-host-service/` untouched, `Cargo.lock` and all `Cargo.toml` untouched, every touched production Rust file `< 1000` lines, `+0` `.unwrap()`/`.expect()` in production Rust.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ade-pi-precompaction-and-keychain-duplicate-backoff` | `thr_670635a35a9f4de599ac7daddf872df6` | Item 1 (`goat2-engine-sdk` Pi pre-compaction) | `5d55179b3` (2026-12-20) |
| `feat/ade-pi-precompaction-and-keychain-duplicate-backoff` | `thr_670635a35a9f4de599ac7daddf872df6` | Item 2 (`goat2-host-kit` Keychain duplicate backoff) | `349b943e2` (2026-12-20) |

## Verification Proofs

All commands executed fresh on `349b943e2` (prior to devlog commit), exit code `0`:

- **Fail-first RED baselines (before implementation)**:
  - `cargo test --locked -p goat2-engine-sdk --lib pre_compaction` -> FAILED (stub rejected triggers/opt-outs/latch)
  - `cargo test --locked -p goat2-host-kit --lib keychain_write_tests` -> FAILED (`0 passed; 7 failed`)
- **Post-implementation GREEN runs (on `349b943e2`)**:
  - `cargo fmt --check` -> PASS (`0` diffs)
  - `cargo clippy --locked -j 2 --no-deps -p goat2-engine-sdk -p goat2-host-kit --all-targets -- -D warnings` -> PASS (`0` warnings)
  - `cargo test --locked -p goat2-engine-sdk --lib pre_compaction` -> PASS (`6 passed; 0 failed`)
  - `cargo test --locked -p goat2-engine-sdk --lib pi::tests` -> PASS (`4 passed; 0 failed`)
  - `cargo test --locked -p goat2-engine-sdk --test pi_pre_compaction` -> PASS (`4 passed; 0 failed`)
  - `cargo test --locked -p goat2-engine-sdk --test pi_send_gate` -> PASS (`9 passed; 0 failed`)
  - `cargo test --locked -p goat2-engine-sdk --test pi_fake` -> PASS (`64 passed; 0 failed`)
  - `cargo test --locked -p goat2-host-kit --lib keychain_write_tests` -> PASS (`7 passed; 0 failed`)
  - `pnpm check:ratchets` -> PASS (`rust-production-unwrap-expect` `1901/1943` unchanged, `rust-file-lines-over-1000` `133/134` unchanged, `os-side-effect-apis` `0/0`, `crate-layer-violations` `0/0`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- **Independent C-Gate audit** (reported by Neon high reviewer `thr_a1b05dfef121a895a1600c2ed2c8f796`, 2026-12-20): **`APPROVE`** (`0` P0, `0` P1; 2 non-blocking P2 notes).

**NOT RUN:** Whole-workspace Cargo test sweep (intentionally omitted per focused-test guardrail); macOS native `Security.framework` live Keychain integration test (executed on Linux; no Rust `SecItemAdd`/`SecItemUpdate` callers exist in the workspace yet).

## Open Gaps

1. **P2 (non-blocking)**: Remove the no-op `else if is_falsy(val)` branch and unused `is_falsy` helper in `crates/goat2-engine-sdk/src/pi/pre_compaction.rs` in a future cleanup slice.
2. **P2 (future integration)**: When a Rust macOS Keychain write adapter is introduced behind an `OS-KEYCHAIN`-compliant person-initiated flow, implement `goat2_host_kit::keychain_write::KeychainWriteBackend` and route writes through `write_keychain_item_with_default_backoff` / `write_keychain_item_with_default_backoff_async`.
