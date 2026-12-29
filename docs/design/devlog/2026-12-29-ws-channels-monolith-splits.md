# Host WS & Host Channels Monolith Splits (`remote_settings`, `ws/phone`, `unified_manager`, `bridge_client`)

## Goal
Decompose 4 remaining `> 1,000`-line production Rust monoliths (6,879 lines total) in `goat2-host-ws` and `goat2-host-channels` into cohesive, `<= 1,000`-line submodules, eliminate intra-module copy-paste duplication, and clear all 4 files from the `rust-file-lines-over-1000` ratchet while preserving 100% of security, redaction, WS/phone-policy, channel-runtime, allowlist, and public/crate API invariants with zero edits outside exact scope.

## Baseline & Audit Evidence
- Baseline commit: `4bc33b8cce` (`origin/goat2`, 2026-12-29).
- Observed baseline line counts (`wc -l`):
  - `crates/goat2-host-ws/src/ws_remote/remote_settings.rs`: 1,900L
  - `crates/goat2-host-ws/src/ws/phone.rs`: 1,505L
  - `crates/goat2-host-channels/src/unified_manager.rs`: 1,841L
  - `crates/goat2-host-channels/src/bridge_client.rs`: 1,633L
- Observed baseline ratchet (`pnpm check:ratchets` on `4bc33b8cce`): `rust-file-lines-over-1000` = `117 / 118`.
- Observed allowlist / pinned-filename audit (`rg` across `scripts/`, `crates/goat2-host/tests/`, `.github/`):
  - None of the 4 files appear in `crates/goat2-host/tests/vault_fence_starts.rs`.
  - `scripts/surface-parity.json:242` references `crates/goat2-host-ws/src/ws/phone.rs`.
  - Existing `#[path = "..."]` child modules (`phone_*.rs`, `remote_settings_tests.rs`, `unified_manager_slack.rs`, `unified_manager_tests.rs`) resolve relative to the 4 root `.rs` files, and `apps/web/src/__tests__/seamContracts.test.ts:89` reads `crates/goat2-host-ws/src/ws/phone.rs` directly.

## Decisions
1. **Keep the 4 root `.rs` files in place (Rust 2018+ module layout, not `mod.rs`)**: preserves pinned filenames (`scripts/surface-parity.json`), keeps every sibling `#[path = "..."]` child and test module untouched, and keeps zero changes in `lib.rs` or any sibling PR surface.
2. **Cohesive submodule boundaries (16 files total, 126–747L each, max 747L)**:
   - `crates/goat2-host-ws/src/ws_remote/remote_settings.rs` (690L) + `remote_settings/{filter.rs (516L), guards.rs (330L), peer_ops.rs (431L)}`: isolates `PeerSecretFilter` redaction, fail-closed overwrite/cleanup guards, and peer request-key scoping / provider-flow / fleet-routing / device-relay executors. Deduplicated 12 inline `redact_host_value` + `redact_value_strings` pairs into `PeerSecretFilter::redact_host_and_value`, `ProviderOptionDescriptor` header filtering into `sanitize_option_header`, routine/bot overwrite checks into `refuse_hidden_fields_overwrite`, and settings/provider request-id scoping into `scope_peer_request_id` (returning `Box<CommandError>` to satisfy `clippy::result_large_err` without suppression).
   - `crates/goat2-host-ws/src/ws/phone.rs` (440L) + `phone/{auth.rs (495L), session.rs (299L), connection.rs (333L)}`: isolates admission/grants/HTTP auth middleware, `PhoneSession` live policy/revocation state, and `PhoneListener`/upgrade/`PhoneHello`/close lifecycle. Deduplicated `ConnectInfo<PhoneAddr>` extraction (`phone_addr`), scope-forbidden JSON envelopes (`forbidden_scope_response`), and 1s-bounded close (`close_socket_bounded`).
   - `crates/goat2-host-channels/src/unified_manager.rs` (405L) + `unified_manager/{oauth.rs (635L), connections.rs (747L), helpers.rs (126L)}`: isolates managed OAuth / loopback callback reconciliation, connection CRUD/lifecycle, and shared guards/error mappers. Deduplicated `get_connection` to delegate to `load_connection_with_links`.
   - `crates/goat2-host-channels/src/bridge_client.rs` (560L, retaining existing `#[cfg(test)] mod tests`) + `bridge_client/{oauth_store.rs (345L), http.rs (515L), ws.rs (319L)}`: isolates bounded atomic-0600 `PendingChannelOAuthStore`, HTTPS `BridgeHttpClient` / `BridgeClientConfig`, and `BridgeWsRunner`. Deduplicated `peek_matching` / `take_matching` lookup/expiry/platform checks into `PendingChannelOAuthStore::find_valid_index`.
3. **Do not touch `scripts/ratchets.json` or any file outside exact write scope**: leaves ceiling lowering to coordinator batching and avoids merge conflicts with sibling lanes.
4. **R1 C4 review P3 follow-through**: tightened 5 file-local `pub(super)` helpers (`is_short_exact`, `redact_value_strings`, `has_phone_scope`, `has_phone_speech_scope`, `resolve_bridge_auth`) to private (`7796625cfd`), ensuring callers cannot bypass `PeerSecretFilter::redact_host_and_value`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/host-ws-channels-monolith-splits` | host-ws & host-channels monolith splits lane | 4 monolith splits (16 Rust files) + devlog | `7796625cfd` code tip (2026-12-29), awaiting devlog commit + Stage 1 PR |

## Verification Proofs
All observed fresh on `7796625cfd022a19e8f7afa386a911ebfe057346`:
- `scripts/disk-preflight.sh` -> exit 0 (`disk-preflight: ok`, `dev-machine-check: ok`).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-host-ws -p goat2-host-channels -- -D warnings` -> exit 0 (0 warnings).
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ws -p goat2-host-channels` -> exit 0 (`goat2-host-channels`: 572 + 1 + 3 = 576 passed, 0 failed; `goat2-host-ws`: 833 + 1 + 5 + 5 + 6 = 850 passed, 0 failed, 1 pre-existing ignored). Note: `TMPDIR=/tmp` avoids the harness's inherited `TMPDIR` under the GOAT data directory, which `create_project` rejects as a sensitive workspace root in `ws_remote::remote_projects::tests::the_owner_answers_its_projects_with_its_secrets_redacted`.
- `cargo check --locked -p goat2-host --tests` -> exit 0 (verifies downstream crate + integration tests including `crates/goat2-host/tests/ws_host.rs` and `vault_fence_starts.rs`).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: `113 / 118`, down from `117 / 118`, clearing all 4 monoliths; `rust-file-lines-over-5000`: `0 / 0`).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Replacement check (`rg`) -> each deduplicated helper exists in exactly 1 definition with 0 leftover copies; `git diff --stat crates/goat2-host-core/src` -> 0 lines.
- Independent Cross-Model C4 Review (Round 1 on `b265c70720`, Claude Opus 5.6 `high`): **PASS** (0 P0, 0 P1, 0 P2; 2 actionable P3s addressed in `7796625cfd` and verified above).

`NOT RUN:` Full workspace `cargo test --workspace`, `apps/web/src/__tests__/seamContracts.test.ts` (verified by code inspection in R1 that `ws/phone.rs` `#[path]` directives are unchanged), Windows-only `#[cfg(windows)]` test in `bridge_client.rs` (macOS host), and `ci:train` / GitHub-hosted PR Fast Gate (runs on PR open).

## Open Gaps
- Pre-existing P3 noted by R1 (unrelated to this refactor): in `crates/goat2-host-channels/src/bridge_client/ws.rs:307` (originally `bridge_client.rs:1168`), `queue.send(item).await` inside `serve_session` could stall the loop if the 64-slot channel fills, delaying Stop/acks/shutdown. Deferred to a separate follow-up outside this refactor scope.
- Stage 1 Batch/Train policy: PR opened against `goat2` and left unmerged for coordinator batching via `ci:train`.
