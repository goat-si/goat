# Final Tail Splits and Production Unwrap Hardening

## Goal
Decompose the final 3 remaining non-`physical_ios` >1,000L / cliff Rust files (`crates/goat2-host-device/src/device/test_support.rs`, `crates/goat2-engine-acp/src/engine/protocol_v2_tests/permissions_and_events.rs`, and `crates/goat2-host-forge/src/forge/native/http.rs`) into cohesive modules well below the size ceilings while preserving every public export and test, and eliminate genuine production `.unwrap()` / `.expect()` panic sites across `crates/goat2-host-forge/src/` and `crates/goat2-host-device/src/device/` (excluding `physical_ios/` and `device/toolchain*`).

## Baseline & Audit Evidence
- Original branch baseline: `d3a821103c1` (`origin/goat2`), audited 2026-12-29.
- Merged `origin/goat2` (`87543ad5e61`, Train #9 / Debloat Wave 1 `#7903`) forward on 2026-12-30 (no rebase/force-push).
- Observed file sizes at original baseline:
  - `crates/goat2-host-device/src/device/test_support.rs`: 1,007 lines (> 1,000L ratchet)
  - `crates/goat2-engine-acp/src/engine/protocol_v2_tests/permissions_and_events.rs`: 1,142 lines (21 tests; > 1,000L ratchet)
  - `crates/goat2-host-forge/src/forge/native/http.rs`: 1,000 lines (at cliff)
- Allowlist audit (verified untouched):
  - `scripts/secret-access.tsv`: `forge/credentials.rs` (1) and `forge/github_app.rs` (1) unchanged.
  - `scripts/lib/os-side-effect-allowlist.ts`: `device/operations.rs` (3 `xcrun simctl` calls) unchanged.
  - `crates/goat2-host/tests/vault_fence_starts.rs`: `device/local_host.rs` (2 spawns) unchanged.
  - `scripts/lib/spawn-guard-allowlist.ts`: `forge/fenced_starts.rs` unchanged.

## Decisions
1. **Structural decomposition & Orca Debloat compliance (Train #9 `test-files-total`, `test-lines-total`, `test-files-over-1000`, `comment-lines-total` downward-only ratchets):**
   - `device/test_support.rs` (1,007L) -> `test_support.rs` (~440L, fake hub router & handlers; skipped by `route_wire_classification::is_test_file` and classified as non-test helper by `ratchet-test-bloat.ts`), `test_support/hub_state.rs` (~308L, `FakeHubDevice`/`FakeHubLog`/`FakeHubState` + PNG fixtures), `test_support/fake_host.rs` (~235L, `FakeServer`/`FakeDeviceHost` + setup helpers). All existing `pub` exports preserved at `device::test_support::*`.
   - `protocol_v2_tests/permissions_and_events.rs` (1,142L) -> compacted in-place to ~650L by deduplicating repeated `ActiveTurn`, permission JSON, TOCTOU update, timeout, and steer-cancellation boilerplate into local helpers while preserving all 21 `#[test]`/`#[tokio::test]` functions and every assertion verbatim (drops both `rust-file-lines-over-1000` and `test-files-over-1000` while adding 0 new test files and net-negative test lines).
   - `forge/native/http.rs` (1,000L) -> `http.rs` (38L, Train #9 tightened module docs & re-exports), `http/client.rs` (437L, `ForgeHttpClient` + `send` loop + body reader with Train #9 tightened comments), `http/types.rs` (368L, config/method/error/auth/request builders with Train #9 tightened comments), `http/response.rs` (159L, `ForgeResponse` + status mapping + `Retry-After` parsing).
2. **Production `.unwrap()` / `.expect()` hardening (36 genuine production sites eliminated):**
   - `forge/mod.rs` (5): poisoned mutex recovery via `lock_state` (`PoisonError::into_inner`, matching `forge/read_flight.rs`); wrap-safe collision-checked `next_surface_id`.
   - `forge/credentials.rs` (2): RFC 2104 zero-padded 64-byte key for infallible `Hmac::<Sha256>::new`; infallible length-prefixed SHA-256 framing in `watch_scope_key`.
   - `forge/git_actions/status.rs` (2): propagate semaphore close via `GitActionError::Unavailable` in `WorktreeSlot::read` and `let Ok(_global) = ... else { return; }` in background index refresh.
   - `forge/pr_watch/changes.rs` (2) & `cursor.rs` (1): `map_or_else` fallback in `context_bytes`; `OnceLock<Option<Regex>>` for `CODERABBIT_ACK_PATTERN`; propagate serialization failure as `None` via `collect::<Option<Vec<_>>>()?`.
   - `forge/merge_proof.rs` (9): `filter_map`/optional `LazyLock<Option<Regex>>` plus fail-closed `all_rules_compiled()` marking `scan.complete = false` if any rule failed to compile (covered by existing `merge_proof_tests.rs`).
   - `device/hub_routes.rs` (4) + `device/hub_proxy.rs`: replaced all 4 runtime regex lists with exact structural path matchers (`is_allowed_path`, `is_mutable_path`, `is_allowed_ws_path`, `webrtc_signal_kind`), verified against 283,003 test paths with 0 mismatches in C4 review.
   - `device/local_host.rs` (2): replaced per-call `Regex::new(r"\bemulated\b")` / `r"\bimagefile\b"` with ASCII word-boundary `contains_word` helper matching emulator help output.
   - `device/media_tickets.rs` (1): RFC 2104 zero-padded 64-byte key for infallible `HmacSha256::new`.
   - `device/operations.rs` (5) & `device/actions_android.rs` (3): `OnceLock<Option<Regex>>` / `LazyLock<Option<Regex>>` (covered by existing `operations/tests.rs` and `actions_android::tests`).
   - **Intentionally kept explicit `.expect()` sites:** `device/proxy.rs` (`build_hub_http_client`, 1 site — preserves `no_proxy()` and avoids a hidden panic inside `reqwest::Client::new()`); 5 `#[cfg(any(test, feature = "test-support"))]` test-helper assertions in `device/test_support/{fake_host,hub_state}.rs`.
3. **Cross-Model C4 Pre-PR Review (Round 1, `anthropic/claude-opus-5-6`, `high`, `full-access`):**
   - Reviewed commit `b333a74519bca1709486273a289bf37aefd67c17` -> Verdict: **APPROVE** (0 P0, 0 P1, 1 P2, 3 P3s); all 4 non-blocking findings addressed in `c09fe394a75`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/final-tail-splits-and-unwrap-hardening` | Scoped `$cxc-loop` lane (PR #7834) | Final 3 tail splits + 36 production unwrap/expect sites hardened + Train #9 forward merge | Forward-merged `origin/goat2` `87543ad5e61` (2026-12-30) |

## Verification Proofs
Re-run fresh on final HEAD after Train #9 forward merge:
- `rustfmt --edition 2024 --check` on all modified/created `.rs` files -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-host-device -p goat2-host-forge -p goat2-engine-acp -- -D warnings` -> exit 0, 0 warnings.
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-ws --test route_wire_classification` -> 5 passed, 0 failed.
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-engine-acp --lib protocol_v2_tests` -> 75 passed, 0 failed (`permissions_and_events` = 21/21 tests).
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-forge --lib -- --skip pr_batch_reads::tests` -> passed (4 pre-existing Windows-only `Path::new("/repo").is_absolute()` failures in untouched `pr_batch_reads_tests.rs`).
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-device --lib -- --skip android_env::tests` -> passed (4 pre-existing Windows path-separator failures in untouched `android_env_tests.rs`).
- `pnpm check:ratchets` -> exit 0 (all ratchets pass/lowerable, including Train #9 `test-files-total`, `test-lines-total`, `test-files-over-1000`, `comment-lines-total`, `rust-file-lines-over-1000`, `rust-production-unwrap-expect`).
- `py scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- `.dSYM` count in `target/` -> 0.
- `NOT RUN:` `cargo test --workspace` (Windows pagefile limit on concurrent integration-test linking; Linux/macOS `ci:train` covers full workspace and platform-specific `android_env_tests.rs` / `pr_batch_reads_tests.rs`).

## Open Gaps
- Stage 1 Batch/Train PR #7834 updated with Train #9 forward merge (do not merge directly); full cross-platform Rust verification runs in `ci:train`.
