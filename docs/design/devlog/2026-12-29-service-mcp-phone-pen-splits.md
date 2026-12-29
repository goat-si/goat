# Decompose 5 Rust Monoliths (`service`, `mcp`, `phone`, `pen-proto`)

## Goal
Decompose 5 production Rust monoliths (7,075 total lines) into cohesive `<= 1,000L` submodules—clearing 5 files from `rust-file-lines-over-1000`—while eliminating intra-module boilerplate duplication and preserving 100% of security, updater, OAuth, circuit-breaker, phone-provisioning, Noise/ML-KEM-768, external API, and allowlist-pin invariants with zero edits outside the exact lane write scope.

## Baseline & Audit Evidence
- **Base commit (`origin/goat2`):** `4bc33b8cce` (2026-12-29).
- **Target monoliths (observed via `wc -l` on `4bc33b8cce`):**
  1. `crates/goat2-host-service/src/service/fleet_updater/live_backend.rs`: 1,556L
  2. `crates/goat2-host-mcp/src/oauth/flow.rs`: 1,447L
  3. `crates/goat2-host-mcp/src/mcp/circuit_breaker.rs`: 1,342L
  4. `crates/goat2-phone/src/provision.rs`: 1,410L
  5. `crates/goat2-pen-proto/src/pen/noise.rs`: 1,320L
- **Allowlist & scanner pins audited before editing (observed via `rg` on `4bc33b8cce`):**
  - `crates/goat2-host/tests/vault_fence_starts.rs:250` pins `goat2-host-service/src/service/fleet_updater/live_backend.rs` at 3 `Command::new(` calls with `Asks` (`vault_fence::` / `fenced_start::`).
  - `crates/goat2-host/tests/vault_fence_starts.rs:334` pins `goat2-phone/src/provision.rs` at 3 `Command::new(` calls with `PHONE`.
  - `scripts/secret-access.tsv:17,30` pins `FileSecretStore::open` (1) and `load_sealed_connector_secret` (1) in `crates/goat2-host-mcp/src/oauth/flow.rs`.
  - `scripts/ci-select-rust-crates.test.py:547` references `crates/goat2-pen-proto/src/pen/noise.rs`.

## Decisions
- **Rust 2018+ `foo.rs` + `foo/*.rs` submodule layout (lane, 2026-12-29):** Kept every root filename intact and placed allowlist-pinned calls in their exact root files (`live_backend.rs`, `provision.rs`, `flow.rs`) with 0 pinned calls in child submodules, avoiding any out-of-scope allowlist or crate-root edits.
- **Targeted intra-module deduplication (lane, 2026-12-29):**
  - `live_backend/opencodex.rs`: extracted `unreadable_disk_state()` (4 repeated fail-closed literals) and `read_bounded_opencodex_json()`.
  - `oauth/flow/revocation.rs`: extracted `remove_and_revoke_locked()` across the 3 identical lock-held load/enqueue/remove/attempt paths in `revoke` and `revoke_account`.
  - `mcp/circuit_breaker.rs`: extracted `BreakerInner::lock_table()` across 8 repeated poison-recovering mutex locks.
  - `pen/noise/kdf.rs`: extracted `derive_invite_id()` and `derive_psk()`.
  - `pen/noise/handshake.rs`: extracted `InitiatorHandshake::into_classical_session()` and `ResponderHandshake::mix_responder_ephemeral()`, and wrapped `eph_priv`/`psk` copies in `Zeroizing::new(...)` inside `write_explained_refusal` and `write_message2` (same wire output, tighter secret wiping).
- **Resulting file sizes (observed via `wc -l` on `b5f03e2ecb`, max 610L):**
  - `fleet_updater/live_backend`: `live_backend.rs` (463L), `opencodex.rs` (395L), `probes.rs` (467L), `server_update.rs` (155L), `versions.rs` (112L).
  - `oauth/flow`: `flow.rs` (489L), `callback.rs` (340L), `pending.rs` (133L), `revocation.rs` (355L), `token.rs` (206L).
  - `mcp/circuit_breaker`: `circuit_breaker.rs` (410L), `permit.rs` (215L), `types.rs` (194L), `tests.rs` (534L).
  - `goat2-phone/provision`: `provision.rs` (456L), `archive.rs` (303L), `cache.rs` (395L), `types.rs` (310L).
  - `pen/noise`: `noise.rs` (91L), `cipher.rs` (237L), `handshake.rs` (610L), `kdf.rs` (165L), `payload.rs` (282L).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/service-mcp-phone-pen-monolith-splits` | Antigravity lane (Gemini Neon High) | 5 monolith splits + this devlog | Code commit `b5f03e2ecb` (2026-12-29), awaiting `ci:train` batch merge |

## Verification Proofs
All commands observed on `b5f03e2ecb` (Rust code unchanged after this commit):
- `scripts/disk-preflight.sh` -> exit 0 (101 GB free; `dev-machine-check` ok with kache 2.4.0).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-pen-proto -p goat2-phone -p goat2-host-service -p goat2-host-mcp -- -D warnings` -> exit 0.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test vault_fence_starts` -> `1 passed; 0 failed`.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-pen-proto -p goat2-phone -p goat2-host-service` -> `goat2-host-service`: `878 passed; 0 failed; 1 ignored`; `goat2-pen-proto`: `88 unit + 58 integration = 146 passed; 0 failed`; `goat2-phone`: `419 passed; 0 failed`.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp -- --skip stdio_pool::teardown_tests` -> `610 passed; 0 failed; 1 ignored; 16 filtered out` (covers all `oauth` and `circuit_breaker` suites).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: `112 / 118`, 5 files cleared; `scripts/ratchets.json` left untouched per write scope).
- `python3 scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
- `node scripts/check-secret-access.ts` -> `49 pinned rows match all production readers`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `git diff --stat -- crates/goat2-host-core/src` -> empty (`0` lines).
- **Independent Cross-Model C4 Review (reported by Codex `anthropic/claude-opus-5-6`, `high`, Round 1 on `b5f03e2ecb`):** **APPROVE** (`0 P0`, `0 P1`, `0 P2`, `4 P3`).
- `NOT RUN:` `goat2-host-mcp` `stdio_pool::teardown_tests` (16 tests skipped locally due to known local teardown hang; `stdio_pool` untouched), Windows/Linux cross-OS builds (delegated to CI/batch train).

## Open Gaps
All P3 follow-ups from independent C4 review (fix-forward, non-blocking):
1. **P3 (pre-existing):** `crates/goat2-pen-proto/src/pen/noise/handshake.rs:569-570` copies `k_i2r`/`k_r2i` into plain `[u8; 32]` arrays; wrap in `Zeroizing::new(...)`.
2. **P3 (pre-existing):** `crates/goat2-phone/src/provision/cache.rs:193-208` verifies cached binary SHA-256 against manifest but does not re-verify cached `classes.dex` hash before returning it.
3. **P3 (pre-existing):** `crates/goat2-host-mcp/src/oauth/flow/callback.rs:302-307` (`McpOAuthBroker::endpoint_policy`) has 0 callers and can be removed in a follow-up cleanup.
4. **P3:** `run_tool_bounded` (`crates/goat2-phone/src/provision.rs:297`) and internal items in `crates/goat2-host-mcp/src/mcp/circuit_breaker.rs:26,42,60,66,339` can be narrowed back to private since child submodules can access parent private items directly.
