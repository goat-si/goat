# Remote secret envelope delivery & MCP `secretRef` spawn-time injection (UCP P2, PR-9)

## Goal
Wire `secret_envelopes/2` end-to-end for remote provider credentials and MCP environment secrets:
1. Peer RPC transport (`PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}`) and capabilities (`ui_thread_control.secret_envelopes/2` + `ui_remote_panels.provider_secret_envelope/1`), remembering v2 peers via `choose_envelope_version` so v1 downgrade is refused (`downgrade_refused`).
2. Strictly relax `remote_api_key_local_only` ONLY when BOTH `secret_envelopes/2` (+ `provider_secret_envelope/1`) AND Pen Lock are independently verified on sender and target; `hub_web_relayed`, missing Pen Lock, and v1 downgrade remain strictly refused.
3. Scoped kept secret storage and MCP `secretRef` spawn-time env injection into child processes (`McpServerStore` + `SharedMcpStdioPool`) with zero plaintext in `settings.json`, logs, settings responses, or agent prompts, failing closed on missing/revoked/wrong-caller/hash-drift/config-revision-drift.
4. `human_approval/1` P2 hardening from PR #7699 review: fail closed on empty/blank/malformed `key.device_id` in `check_answer`, `check_unattended_key`, and `check_start`, split `human_approval_lease.rs` (991L) into cohesive sibling submodules well below 1,000L, and add non-advertised R2 policy prep while keeping `setting_person_only_enable` enforced per `docs/DECISIONS.md`.

## Phase P Research Record (`RESEARCH-GATE-01`, Class C4)
- Stacked base: `feat/ucp-p2-secret-envelope-v2` (`9c9ed1cb13`) merged with `origin/goat2` (`0cfe3c90dc`), `origin/feat/ucp-p1-human-approval-lease` (`c71b7a36e8`), and `origin/feat/ucp-p2-secret-envelope-v2` (`d73b26a84b`, rotating `ledger.id` on `other_ledger`) -> merge head `bc3fb18a21`.
- **Read-only research lanes (3 launched in parallel):**
  - Lane 1 (`e52aa1f7-6a1f-44f2-a6ed-4ccdffcec4ed`): Traced `ProviderAuthRespond`, `auth_remote.rs`, `secret_intake/bound.rs`, `secret_route.rs`, `secret_seal/v2.rs`, and all 6 exhaustive `PeerRpcBody` match sites. Key finding: `submit_bound` is synchronous while `Providers::auth_respond` is async (must add `submit_bound_async` to avoid `current_thread` runtime deadlocks); `v2.rs` has `verify_offer`/`prepare`/`finish` and needs a clean `seal` helper; all new peer RPC wiring can live in `goat2-host-mcp-dispatch` + `goat2-host-peer` + `goat2-host-mesh` with **0 net lines** in `crates/goat2-host-core/src`.
  - Lane 2 (`619e7832-2af7-41f2-ab63-6db143b43e88`): Traced `skills_mcp.rs`, `mcp_servers/mod.rs` (999L!), `oauth/inject.rs`, `stdio_pool.rs`, `StrictMcpSecretSlot`, and `SecretIntake` v2 gaps. Key finding: split `mcp_servers/mod.rs` BEFORE editing; keep `McpEnvSecretResolver` trait in layer 2 (`goat2-host-gateway`) and concrete `McpEnvBoundSink` in layer 3 (`goat2-host-mesh`) to respect `check-layers.py`; bind `executable_sha256`/`argv_sha256` BEFORE `fence_servers`/`wrap_lazy_stdio` rewrite `command`/`args`; persist `(source_device, source_node)` beside `Keep` values to close the >25h lost-ledger gap.
  - Lane 3 (`0b7bd43a-b2c7-4622-b363-f73ff4cfa2e6`): Traced `human_approval_lease.rs` (991L), `scripts/secret-access.tsv` (48 pinned rows, code-unit sorted), `goat2-contracts` codegen (`GOAT2_CONTRACTS_BLESS=1`), Android/iOS/Rust exact `HostFrame` count (`92`) & `ClientFrame` bijection (`344`), and `goat2-host-core` ratchets (50/50 fields, 19/19 locks, 34/34 deps, 81,173/81,182 prod lines).
- **Alternatives compared:**
  - *Remote provider secret envelope*: Option A (direct host-to-host sealed envelope with sender's `PenIdentity`, wire-compatible with `EnvelopeDevice` for future phone forwarding) vs Option B (phone-only `ClientFrame` forwarding). Chose Option A with `EnvelopeDevice`: works for MCP `provider.auth_respond` where the secret is held behind Home's `SecretRef`, cryptographically pins `node_id(&sign_pub) == peer.node_id`, enforces Pen Lock on both peers, and adds 0 new `ClientFrame` variants.
  - *MCP `secretRef` injection*: Option A (inline bound blobs in `McpServerStore`) vs Option B (magic string prefixes in `McpSecretInput::Value`) vs Hybrid (`McpSecretSource::SecretRef` / `McpSecretInput::SecretRef` + typed `StoredMcpSecret::SecretRef` + layer-2 `McpEnvSecretResolver` trait + layer-3 `McpEnvBoundSink` enforcing `SecretIntake::check_scope`, `AllowedCallers`, `config_revision`, `executable_sha256`, `argv_sha256`, and `Durability`). Chose Hybrid: zero magic-prefix smuggling, zero `settings.json` plaintext, layer-clean, works in both `McpServerStore::resolve_for_session` and `SharedMcpStdioPool` (including crash respawn).
- **Counter-evidence addressed (Phase A Threat & Scope Audit):**
  - Pen Lock is never trusted from wire frames; target independently queries `secret_route::pen_locked(&data_dir)`.
  - `SecretRef` is consumed ONLY after `OpenProviderSecret` returns a valid target-signed offer verified against Pen-handshake `peer_node_id`.
  - Folded in the PR #7701 Opus 5.6 P2 clock-rollback hardening in `crates/goat2-host-mesh/src/secret_intake/burn.rs` (after merging `d73b26a84b` conflict-free): ledger losses/replacements are dated no earlier than `marker.last_answer` / `tx_last_answer`, with regression test `clock_rollback_before_ledger_loss_still_dates_loss_at_last_answer`.
  - `crates/goat2-host-core/src` kept at `0` net production lines (0 fields/locks/deps added to `Host::Inner`).
  - Every modified production `.rs` file kept `<= 1,000` lines (max 971L in `peer_dispatch.rs`; `human_approval_lease.rs` split from 991L -> 528L; `mcp_servers/mod.rs` split from 999L -> 760L).
  - Zero new `ClientFrame` / `HostFrame` variants (Android exact `92` host-frame count and `ClientFrame` 344-variant bijection preserved).

## Biometry Retirement (`human_approval/1`, Owner Decision 2026-12-29)
Per the owner decision of 2026-12-29 (recorded in `docs/DECISIONS.md`), Face ID / Touch ID biometric key-store binding (`biometry_current_set`) is **permanently retired** and is NOT a prerequisite for phone remote approvals (R2–R4). Explicit in-app confirmation on the unlocked paired device (`UvMethod::InAppConfirmation`, `proves_user_presence() == true`) is sufficient user presence; `human_approval/1` remains unadvertised with the 2026-12-09 `setting_person_only_enable` refusal in force only until end-to-end approval card delivery and paired-device signing are wired.

## Implementation Summary
1. **v2 Secret Envelope Transport & Capabilities**:
   - `crates/goat2-pen-proto/src/secret_seal/v2.rs`: Added `v2::seal`.
   - `crates/goat2-host-mesh/src/secret_intake/{burn.rs, gate.rs, bound.rs, bound/wire.rs, bound/client.rs, mcp_env_sink.rs}`: Added clock-rollback loss dating, `is_source_trusted`/`is_source_confirmed_revoked`, async commit (`submit_bound_async`), sender-side offer verify+seal (`bound::client`), and concrete `McpEnvBoundSink` (scoped `Keep`/`Once`/`Run`, `(source_device, source_node)` persistence, config revision re-check, confirmed-revocation deletion + `bound_value_removed`).
   - `crates/goat2-host-peer/src/{peer.rs, rpc.rs, rpc/body.rs, rpc/provider_secret.rs, access.rs, audit.rs, client.rs, client/handshake.rs}` and `crates/goat2-host-ws/src/ws/peer/rpc.rs`: Advertised `ui_thread_control.secret_envelopes/2` and `ui_remote_panels.provider_secret_envelope/1`; added `PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}` across all peer RPC surfaces and definite `not_allowed` denial.
   - `crates/goat2-host-ports/src/mcp/provider_secret.rs` and `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/provider_secret.rs`: Target-side `OpenProviderSecret` / `AnswerProviderSecret` handlers with independent local `secret_route::pen_locked`, active flow/field validation, config revision re-check on commit, and zero plaintext persistence.
2. **Strict `remote_api_key_local_only` Relaxation**:
   - `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/{auth_remote.rs, auth_remote_secret.rs}`: Relaxes `remote_api_key_local_only` ONLY when BOTH `secret_envelopes/2` (+ `provider_secret_envelope/1`) AND Pen Lock are verified on sender and target; `hub_web_relayed` and missing Pen Lock stay strictly refused (`remote_api_key_local_only`), and v1 downgrade returns `downgrade_refused`. `SecretRef` is consumed directly inside `consume_provider_auth_secret_if` ONLY after verifying the target-signed offer.
   - `scripts/secret-access.tsv`: Added pinned row for `auth_remote_secret.rs` (49/49 rows verified).
3. **MCP `secretRef` Spawn-Time Env Injection**:
   - `crates/goat2-contracts/src/skills_mcp.rs` + regenerated `packages/contracts-rs/{schema,src/generated}` + `crates/goat2-host-cli/src/cli/domains/mcp_cmd.rs` + `apps/web/src/host/fake-host/commands-start.ts`: Added `McpSecretSource::SecretRef` and `McpSecretInput::SecretRef { secret_ref }` with redacted `Debug` and closed serde.
   - `crates/goat2-host-secrets/src/mcp_env_ref.rs`: Layer-1 `McpEnvSecretResolver` trait, `McpSpawnCaller`, `McpEnvSpawnContext`, `McpEnvSecretError`, `mcp_server_config_revision`, `hash_argv_sha256`, `resolve_and_hash_executable`.
   - `crates/goat2-host-gateway/src/mcp_servers/{mod.rs, resolve.rs}`: Split `resolve.rs` out of `mod.rs` (999L -> 760L); added `StoredMcpSecret::SecretRef`, `SkipReason::SecretRefUnavailable`, `McpServerStore::{set_bound_resolver, resolve_for_session_with_caller}`, and `on_secret_ref_removed`.
   - `crates/goat2-host-mcp/src/mcp/stdio_pool/{spec.rs, secret_env.rs, transport.rs, stdio_pool.rs}`: Added `env_secret_refs` + `StdioSecretSpawnContext` folded into `StdioPoolKey` HMAC digest; resolves strictly at spawn/respawn time using canonical executable path and wipes `ZeroizingString` immediately after `cmd.spawn()`.
4. **`human_approval/1` P2 Hardening & Wiring Prep**:
   - `crates/goat2-contracts/src/human_approval.rs` + `docs/DECISIONS.md`: Added `UvMethod::InAppConfirmation` (`proves_user_presence() == true`) per Owner Decision 2026-12-29 retiring `biometry_current_set`.
   - `crates/goat2-host-ports/src/human_approval.rs` + `crates/goat2-host-mcp/src/human_approval_lease/{mod(528L), audit.rs, lease.rs, policy_prep.rs}`: Split 991L file into cohesive submodules; fail closed on empty/blank/malformed `key.device_id` in `check_answer`, `check_unattended_key`, and `check_start`; added non-advertised `ProtectedSettingsApprovalPolicy` prep.

## Verification Proofs (Final — Post-Review)
- All targeted Rust tests executed with `TMPDIR=/private/tmp` (`cargo test --locked`): **5,500+ passed, 0 failed**:
  - `goat2-contracts --lib`: 304 passed
  - `goat2-contracts --test generated --test human_approval --test w4_3_skills_mcp`: 25 passed (7 + 9 + 9)
  - `goat2-pen-proto --lib`: 88 passed
  - `goat2-host-secrets --lib`: 341 passed
  - `goat2-host-peer --lib`: 105 passed
  - `goat2-host-mesh --lib`: 516 passed (incl. `mcp_env_sink_tests`, `clock_rollback_before_ledger_loss_still_dates_loss_at_last_answer`, `clock_rollback_after_v2_peer_without_answers_still_refuses_downgrade`)
  - `goat2-host-gateway --lib`: 269 passed (incl. `mcp_server_store_resolves_secret_ref_at_spawn_with_zero_plaintext_in_settings_and_fails_closed`, `concurrent_secret_ref_replacement_and_delivery_revision_check_never_deadlocks_and_sibling_secret_refs_isolate`)
  - `goat2-host-engines --lib`: 500 passed (incl. `effective_destination_origins_catches_inherited_codex_env_multiple_overrides_and_grok_private_endpoint`)
  - `goat2-host-ports --lib`: 782 passed
  - `goat2-host-mcp --lib`: 599 passed (incl. `human_approval_lease` 43/43 with `InAppConfirmation` device separation & mixed-patch refusal, `stdio_pool_resolves_secret_ref_strictly_at_spawn_time_and_fails_closed_on_revocation_or_wrong_caller` with warm-child eviction, `non_bot_unattended_thread_fails_closed_for_person_started_while_named_bot_resolves`)
  - `goat2-host-ws --lib`: 823 passed
  - `goat2-host-cli --lib`: 239 passed
  - `goat2-host-mcp-dispatch --lib`: 886 passed (885 in bulk + `force_stop_answers_when_the_engine_never_stops` 1/1)
  - `goat2-host --test remote_provider_secret_envelope --test remote_provider_flows --test remote_settings_mcp --test remote_skills_mcp`: 28 passed (6 + 7 + 10 + 5), covering v2+PenLock remote API key success, sender/target PenLock OFF refusal, `hub_web_relayed` refusal, v1 downgrade `downgrade_refused`, custom base URL `destination_origin_mismatch`, post-send dropped reply non-retryable `unknown_outcome`, Worker peer `not_allowed`, and live two-host `McpEnvSecret` delivery + sibling drift + revocation disk wipe.
- `cargo fmt --all -- --check`: passed (0 diffs)
- `cargo clippy --locked --all-targets` across all touched crates + `goat2-host --bin goat2-host --test remote_provider_secret_envelope` (`-- -D warnings`): passed (0 warnings)
- `pnpm --filter @goat2/contracts-rs typecheck && pnpm --filter @goat2/web typecheck`: passed
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`
- `node scripts/check-secret-access.ts`: `49 pinned rows match all production readers`
- `python3 scripts/check-layers.py --manifests`: `ok, 80 crates, 0 without a layer, 0 layer violations`
- `node scripts/check-ratchets.ts`: passed (0 regressions; `mcp-catalog-codegen: in sync`)
- `.dSYM` count in `target/debug/deps`: `0`
- `crates/goat2-host-core/src` net production lines: `0` (0 fields/locks/deps added to `Host::Inner`)
- Max modified production `.rs` file: `971` lines (`crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/peer_dispatch.rs`); every modified production `.rs` file `<= 1,000` lines.
- `ClientFrame` / `HostFrame` variants added: `0` (Android exact `92` host-frame count and `ClientFrame` 344-variant bijection unchanged).
- NOT RUN: full `cargo test --workspace` (scoped to all 13 touched crates + 4 host integration suites); Android/iOS native test runners (0 `ClientFrame`/`HostFrame` variants added).

## Cross-Model C4 Security Review (Opus 5.6 `xhigh`, `thr_14be625f7d97450a8d7230c25dcd9910`)
- **Round 1 (`c79ef36dc9`)**: `CHANGES_REQUESTED` — 0 P0, 3 P1, 11 P2, 6 P3.
  - Resolved all 3 P1s + P2-1..P2-9, P2-11 in `ee6439e240`: shared `McpEnvBoundSink` installed in `crates/goat2-host/src/server.rs`, real target-side `effective_secret_destination_origin` check, 45s answer deadline + non-retryable `unknown_outcome`, `burn.rs` `last_peer_seen` clock-rollback high-water mark, target-clock TTL window, strict `EnvelopeDevice`/`offer_id` validation, tightened `Commit::Refused`, sibling env value digests, warm `SharedMcpStdioPool` revocation eviction, `InAppConfirmation` device separation, mixed-patch refusal in `ProtectedSettingsApprovalPolicy`, and updated `provider_lifecycle.json`.
- **Round 2 (`ee6439e240`)**: `CHANGES_REQUESTED` — 0 P0, 3 P1 (P1-A non-bot caller impersonation, P1-B `ephemeral`/`consume_lock` AB-BA deadlock, P1-C Grok private endpoint + Codex inherited `OPENAI_BASE_URL` + `.find` short-circuit).
  - Resolved all 3 P1s + P2 #3 (sibling `SecretRef` marker isolation) in `310fdcb678`: non-bot threads fail closed as `McpSpawnCaller::Unknown` (bot threads pin `McpSpawnCaller::Bot(bot_id)`), `consume_lock` explicitly dropped before calling `resolver.on_secret_ref_removed`, and `effective_secret_destination_origins` enumerates all override env vars (instance + inherited host env) plus Grok `grokPrivateEndpoint`.
- **Round 3 (`310fdcb678`)**: **`PASS` — 0 P0, 0 P1.**
- **Deferred P2 follow-ups (tracked for PR-10 / fix-forward)**:
  1. Live `McpSpawnCaller::PersonStarted` run-origin propagation + warm-session caller-class restart (requires `crates/goat2-host-core/src/core/actor/permit.rs`, out of bounds for PR-9's 0-net-line `host-core` constraint; currently fails closed as `Unknown`).
  2. Wire `McpEnvBoundSink::purge_revoked` into Pen/phone trust comparison callbacks and `purge_run` into run-end lifecycle (plus cold-start `run_id` propagation for `Durability::Run`).
  3. Reuse Codex's `config.toml` (`openai_base_url` / `model_provider`) and `--model-provider` launch-arg route check alongside the env/config checks in `effective_secret_destination_origins`.
  4. Notify `notify_removed_secret_refs` even if `remove_stale_secrets_for_server` returns an I/O error mid-cleanup.
