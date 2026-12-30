# Hardening Production `.unwrap()` / `.expect()` Sites in `goat2-host-terminal`, `goat2-host-kit`, and `goat2-host-service`

## Goal
Eliminate genuine panic-prone production `.unwrap()` / `.expect()` sites across `crates/goat2-host-terminal/src/**`, `crates/goat2-host-kit/src/**` (excluding `sqlite_journal.rs`), and `crates/goat2-host-service/src/**` (excluding `service/fleet_updater/**`) without breaking public APIs, protocol behavior, or fail-closed security invariants, achieving a measurable drop in the `rust-production-unwrap-expect` ratchet.

## Baseline & Audit Evidence
- **Baseline commit:** `2123945b075ace082fb868b45d768a415a0eab23` (`origin/goat2`, 2026-12-29)
- **Initial scope check (observed now):** An exhaustive scan of all 192 `.rs` files in `crates/goat2-pen-relay/src/` and `crates/goat2-pen-cli/src/` found 0 genuine panic-prone production `.unwrap()`/`.expect()` sites (all 1,468 raw matches were inside tests/`#[cfg(test)]`, plus 1 regex false positive on the `Option`-returning domain method `Link::expect()` at `crates/goat2-pen-relay/src/webhook_ingress/uplink.rs:51`). Reported to the coordinator and re-scoped to the three file-disjoint host crates below.
- **Baseline ratchet (`pnpm check:ratchets`, observed now on `2123945b075`):**
  - `rust-production-unwrap-expect`: `1217 / 1610` repo-wide
  - `rust-file-lines-over-1000`: `100 / 118`
- **In-scope baseline inventory (81 in-scope sites + 19 excluded in `service/fleet_updater/test_support.rs`):**
  - `crates/goat2-host-terminal/src/terminal/fake_core.rs`: 46 sites (29 mutex locks, 2 `Option<Arc<watch::Sender>>` fields, 6 `serde_json::to_vec(&Value)` calls, 7 `serve` I/O & decode unwraps, 2 `start_with_version` setup unwraps).
  - `crates/goat2-host-kit/src/` (26 sites; `sqlite_journal.rs` excluded and has 0 sites):
    - `auth/client_token_store.rs`: 2 (`HmacSha256::new_from_slice`)
    - `auth/client_tokens.rs`: 1 (`Regex::new`)
    - `auth/remote_mcp.rs`: 1 (`Regex::new`)
    - `auth/ws_ticket.rs`: 1 (`HmacSha256::new_from_slice`)
    - `http_guard.rs`: 2 (`HmacSha256::new_from_slice`)
    - `http_guard/challenge.rs`: 5 (3 `HmacSha256::new_from_slice`, 2 mutex locks)
    - `locked.rs`: 1 (intentional `#[track_caller]` poison-panicking trait contract)
    - `pressure.rs`: 1 (`hard_reason` `.expect("critical source has a reason")`)
    - `pressure/monitor.rs`: 8 (6 `Monitor` mutex locks + 2 `SystemSampler` mutex locks)
    - `push/sign.rs`: 4 (3 `ring` Ed25519 fixed-length invariants + 1 `SystemRandom::fill`)
  - `crates/goat2-host-service/src/` (9 in-scope sites; 19 in `service/fleet_updater/test_support.rs` excluded):
    - `group_feed.rs`: 1 (`engines` mutex lock)
    - `host_process.rs`: 1 (`close` mutex lock)
    - `keepalive.rs`: 4 (`test_support::write_script`)
    - `ssh/host_prepare.rs`: 3 (`PEM_PRIVATE_KEY_RE`, `LONG_BASE64_RE`, `JOIN_ARG_RE`)

## Decisions
1. **Infallible constant-time HMAC via `ring::hmac`** (`client_token_store.rs`, `ws_ticket.rs`, `http_guard.rs`, `http_guard/challenge.rs`): Migrated from `hmac::Hmac<Sha256>::new_from_slice(...).expect(...)` to `ring::hmac::Key::new(HMAC_SHA256, ...)` with `ring::hmac::sign` and non-deprecated `ring::hmac::verify`, zeroizing ephemeral raw key buffers via `zeroize::Zeroizing`. Preserves exact RFC 2104 digests (verified by known-answer test vector `0e9fee70...c514`) and constant-time verification without custom crypto.
2. **Linear-time ASCII lexical redaction scanners** (`client_tokens.rs`, `remote_mcp.rs`, `ssh/host_prepare/checks.rs`): Replaced 5 static `Regex::new(...).expect(...)` patterns with exact O(n) byte/char scanners (with `remote_mcp.rs` ID scan capped at 65 bytes per `g2mcp_` prefix after Round 1 C4 review caught an O(n^2) adversarial input case).
3. **Mutex poison policy matched to each type's existing semantics**:
   - Poison recovery (`unwrap_or_else(PoisonError::into_inner)`) for `McpChallengeStore::entries`, `pressure::Monitor::inner`, `SystemSampler::{last,last_vm}`, `HostJsonSnapshots::close` (with warning so shutdown still marks closed and removes its own `host.json`), and `FakeCore`.
   - Fail-closed skip with warning for `GroupFeed::engines`, matching `GroupFeed::publish`.
   - Left `crates/goat2-host-kit/src/locked.rs:14` untouched because its documented contract and unit test explicitly require panicking with `PoisonError` at the caller's line.
4. **Fail-closed crypto invariants preserved** (`push/sign.rs`): Replaced `SystemRandom::fill().expect()` in `random_event_id()` with CSPRNG `rand::rng().fill_bytes()` (matching `http_guard.rs`, `challenge.rs`, `ws_ticket.rs`) and added `SeedSigner::try_new`. Kept the 3 fixed-length `ring` Ed25519 contract `.expect(...)` sites behind the existing infallible public APIs rather than weakening crypto or masking panics.
5. **Fallible `try_*` APIs for `test-support` fixtures** (`fake_core.rs`, `keepalive.rs`): Added `FakeCore::try_start_with_version` and `keepalive::test_support::try_write_script` using `?` / `.ok_or_else(...)`, keeping 1 honest boundary `.expect(...)` in each existing `test-support` wrapper to avoid cross-crate signature churn. In `fake_core.rs`, made `FakeState::{lists,kick}` non-`Option`, replaced `serde_json::to_vec(&Value).unwrap()` with `Value::to_string().into_bytes()`, and surfaced TUI launch socket errors via `st.log` + JSON-RPC `internal` error (Round 1 P2 fix).
6. **Defensive fallback in `pressure.rs::hard_reason`**: Replaced `.expect("critical source has a reason")` with an exhaustive `fallback_hard_reason(source)` covering every `HardSource` variant.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/terminal-kit-service-unwrap-hardening` | Rust reliability lane | `crates/goat2-host-terminal/src/**`, `crates/goat2-host-kit/src/**` (excl. `sqlite_journal.rs`), `crates/goat2-host-service/src/**` (excl. `service/fleet_updater/**`), this devlog | `cfd80797132` (code tip before devlog commit, 2026-12-29) |

## Cross-Model C4 Pre-PR Review
- **Reviewer:** Independent Codex `anthropic/claude-opus-5-6` (`reasoningEffort: "high"`, `runtimeMode: "full-access"`).
- **Round 1 (`f16cfb5df97c`, reported 2026-12-29):** `REQUEST_CHANGES` (0 P0, 1 P1, 1 P2, 4 P3).
  - P1: O(n^2) scan in `crates/goat2-host-kit/src/auth/remote_mcp.rs` on repeated `g2mcp_` prefixes (3.1 s on 256 KiB). Fixed in `cfd80797132` by capping ID scan at 65 bytes + repeated-prefix regression test.
  - P2: `fake_core.rs` swallowed failed TUI launch socket connect/read/parse. Fixed in `cfd80797132` by logging `run failed: ...` and returning JSON-RPC `internal` error.
  - P3 addressed: Added independent RFC 2104 known-answer HMAC vector in `crates/goat2-host-kit/src/auth/client_token_store.rs`.
- **Round 2 (`cfd80797132`, reported 2026-12-29):** `APPROVE` (0 P0, 0 P1). Verified 256 KiB repeated-prefix scan dropped from 3.1 s to 2.8 ms (1 MiB: 50.7 s to 10.9 ms) and matched the old regex across 400,000 random fuzz cases; verified `fake_core.rs` error handling and `client_token_store.rs` HMAC vector.

## Verification Proofs
All checks below run fresh on final HEAD before opening the PR (updated in the PR body with the final commit SHA):
- `rustfmt --edition 2024 --check` on all 15 touched `.rs` files -> PASS (0 diffs; max modified file 974 lines <= 1,000).
- `cargo clippy --locked --all-targets -p goat2-host-terminal -p goat2-host-kit -p goat2-host-service -- -D warnings` -> PASS (0 warnings).
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-kit` -> PASS (`471 passed, 0 failed`: 465 lib + 2 `answer_highlights_pack` + 1 `inline_marks_golden` + 3 `resilience_guards`).
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-terminal` -> PASS (`78 passed, 0 failed`).
- `RUST_TEST_THREADS=4 cargo test --locked -j 2 -p goat2-host-service --lib -- group_feed host_process keepalive ssh::host_prepare::checks ssh::host_prepare::tests` -> PASS (`40 passed, 0 failed`).
- `pnpm check:ratchets` -> PASS (`rust-production-unwrap-expect`: `1217 -> 1142`, `-75` sites; `rust-file-lines-over-1000`: `100 / 118`).
- `py scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`0 finding(s)`).
- `.dSYM` bundle check -> `0` `.dSYM` bundles.
- `NOT RUN:` Unix-only `#[cfg(unix)]` compilation, clippy, and tests (`crates/goat2-host-terminal/src/terminal/fake_core.rs`, Unix `group_feed`/`host_process` tests, `checkpoints_e2e`, `remote_panels`) on this Windows host (must be verified by Linux/macOS CI). Full `goat2-host-service --lib` run on Windows hit 2 pre-existing Windows-only failures in untouched files (`service/fleet_updater/live_backend_fence.rs:457` Unix path assertion, strictly excluded from write scope; and `ssh/windows_installers_tests.rs:298`).

## Open Gaps
1. **P3 (follow-up, outside write scope):** Remove now-unused `hmac` and `regex` dependencies from `crates/goat2-host-kit/Cargo.toml`, move `regex` to `[dev-dependencies]` in `crates/goat2-host-service/Cargo.toml`, and update the stale `hmac::Mac::verify_slice` note in `docs/PROVENANCE.md:4084`.
2. **P3 (optional):** Add a wall-clock-free algorithmic counter or benchmark guard if strict CI enforcement of `remote_mcp.rs` O(n) redaction performance is desired.
3. **macOS proof:** `NOT RUN:` clippy and tests on macOS. Linux is covered by the 2026-12-31 refresh below.
4. **Umask-dependent tests (existing, outside this PR):** `uninstall::tests::a_running_app_and_a_command_inside_the_host_block_a_real_run` and `host_restart::tests::an_installed_service_is_started_through_its_manager` fail when the shell umask is `0002`, because their temporary data folder is then group-writable and `write_host_json` refuses it. Both pass with umask `0022`.

## Refresh on 2026-12-31
- Merged `origin/goat2` at `4ce5e85045a08b0e394be08d028c54e920eb326f` as `679a34bb1c`, a normal merge commit with no conflicts. The only file this branch adds over the base is this devlog.
- Trimmed redundant comments in `3cce453416`.
- `close_recovers_poisoned_state_and_removes_own_host_json` failed on Linux with umask `0002`. It now sets its temporary folder to `0700`, as the neighbouring `host_process_tests.rs` test does.
- Totals from `scripts/lib/ratchet-test-bloat.ts` on both trees, base to branch: `test-files-total` 7795 to 7795, `comment-lines-total` 372227 to 372227. `test-lines-total` rises by the unit tests this PR adds. The coordinator chose to keep them, and the total is report-only since #7950.
- `rust-production-unwrap-expect`: 1142 to 1066 (-76).
- Linux runs on `3cce453416` with `RUST_TEST_THREADS=4`: `goat2-host-kit` 576 passed, `goat2-host-terminal` 173 passed and 4 ignored (they need a real herdr-core binary), including the Unix-only `fake_core.rs`. The PR description holds the results for the final head.
