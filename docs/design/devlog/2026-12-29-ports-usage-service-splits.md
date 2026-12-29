# 2026-12-29: Ports & Usage Ledger Service Monolith Splits

## Goal
Decompose 4 remaining production Rust monoliths (`5,350` lines total) into focused submodules with every file `<= 1,000` lines, clearing 4 entries from `rust-file-lines-over-1000` while preserving 100% of external imports/re-exports, allowlist anchors, and security/confinement/control/usage-ledger invariants.

## Baseline & Audit Evidence
- Baseline commit (`origin/goat2`): `4bc33b8cce` (`2026-12-29`).
- Observed initial line counts:
  - `crates/goat2-host-ports/src/forge/ws.rs`: `1,313` lines
  - `crates/goat2-host-ports/src/thread_actions/mod.rs`: `1,289` lines
  - `crates/goat2-host-ports/src/mcp/control_extended.rs`: `1,277` lines
  - `crates/goat2-host-engines/src/providers/usage_ledger/service.rs`: `1,471` lines
- Allowlist and static audit constraints verified before editing:
  - `scripts/lib/unwired-seams.ts` (`SKILL_SET_ENABLED`) parses `fn validate_skill_set_enabled` directly from `crates/goat2-host-ports/src/mcp/control_extended.rs`, so that function remains in the root module.
  - `scripts/lib/ratchet-windows-sync.ts` (`windows-readonly-sync`) requires `#[cfg(unix)]` on directory `File::open(...)?.sync_all()` calls in `thread_actions/receipts.rs` and `thread_actions/snapshots.rs`.
  - `scripts/check-discipline.ts` (`suppression-reason`) requires an inline reason on every added/moved `#[allow(clippy::...)]` attribute.
  - `crates/goat2-host/tests/vault_fence_starts.rs` allowlists program starts (`Command::new`); none of the 4 modules start child processes.

## Decisions
- **Split layout (code commit `c99359dc7d`, zero external crate edits):**
  1. `crates/goat2-host-ports/src/forge/ws.rs` (`34L`) re-exports:
     - `ws/errors.rs` (`164L`): `map_forge_error`, `map_list_error`, `map_git_action_error`, `missing_forge_error`.
     - `ws/confinement.rs` (`306L`): `inside_known_workspace`, `thread_cwd_for_card`, `validate_cwd_and_thread`, bounded `fs_gate` probing.
     - `ws/reads.rs` (`578L`): `ForgeReadRequest`, `TakenRead`, `take_read_frame`, `serve_read`, `execute_read`, `execute_read_scoped`.
     - `ws/subscriptions.rs` (`278L`): `serve_pull_request_subscription`, `serve_vcs_status_subscription`, `serve_vcs_branch_subscription`, deduplicating error emission (`send_subscription_error`), VCS status enrichment/emission (`emit_vcs_status_update` with `VcsStatusEmitCtx`), and branch emission (`emit_vcs_branch_update`).
  2. `crates/goat2-host-ports/src/thread_actions/mod.rs` (`52L`) re-exports:
     - `organize.rs` (`363L`): `OrganizeOp`, `ActorFacts`, `Plan`, `decide`, `decide_auto_settle_with_watches`, `decide_auto_settle`, `on_input_accepted`, `pin_change`, `effective_snoozed`.
     - `promote_plan.rs` (`212L`): `PromoteMode`, `PromoteRequest`, `PromoteOutcome`, `PromotePlan`, `validate_branch_name`, `validate_promote_card`, `ensure_clean_checkout`, `promote_lock_for`.
     - `receipts.rs` (`321L`): receipt constants, locks/guards (`RECEIPTS_LOCK`, `ActiveReceiptGuard`), `ThreadDeleteReceipt`, `ThreadRestoreBundle`, atomic `write_delete_receipts`, and shared `sweep_receipt_snapshot` helper.
     - `snapshots.rs` (`275L`): shared `validate_snapshot_path_lexical` helper, `validate_snapshot_dir`, `remove_snapshot_checked`, `copy_dir_contained`, `copy_dir_recursive`, `copy_thread_dir_held`.
     - `receipts_reconcile.rs` (`155L`): `prune_expired_delete_receipts` (using `sweep_receipt_snapshot`), `reconcile_delete_receipts_locked*`, `reconcile_delete_receipts_on_startup`.
     - `receipts_ops.rs` (`344L`): updated in place to call `sweep_receipt_snapshot`, eliminating 2 duplicated expiry/retired-snapshot pruning loops.
  3. `crates/goat2-host-ports/src/mcp/control_extended.rs` (`120L`, keeps `handles` and `validate_skill_set_enabled` for `unwired-seams.ts`) re-exports:
     - `control_extended/args.rs` (`195L`): all 14 typed `*Args` structs.
     - `control_extended/validation.rs` (`203L`): limits, `bot_create_gate_target`, `bot_update_gate_target` (with shared `optional_present_flag` / `encode_optional_json`), `valid_id` delegating to `valid_client_request_id`, `validate_bot_*`, `validate_bot_face` (with `invalid_bot_face`), `validate_model_selection_syntax`, `is_valid_channel_kind`.
     - `control_extended/settings_schema.rs` (`779L`): `SettingSchemaSpec`, `SETTINGS_SCHEMA` (78 specs), `find_schema_spec`, `validate_schema_keys`.
  4. `crates/goat2-host-engines/src/providers/usage_ledger/service.rs` (`432L`) re-exports and owns `UsageLedgerService` lifecycle/state:
     - `service/wire.rs` (`241L`): `MAX_WIRE_SESSIONS`, `MAX_WIRE_DAYS`, `cap_wire_days`, `cap_wire_hours`, `empty_wire_*`, `to_wire_snapshot`, `snapshot_in_local_tz`.
     - `service/pricing.rs` (`230L`): `PRICING_REFRESH_ERROR_BACKOFF`, shared `with_resident_ledger_and_republish` helper (eliminating duplicate lock/shutdown/republish boilerplate between `set_pricing_overrides` and `refresh_pricing_with`), `apply_pricing_overrides_json`, `reload_pricing_overrides_from_disk`, `refresh_pricing*`, `pricing_status`, `pricing_refresh_loop`.
     - `service/scan.rs` (`606L`): idle release methods, `publish_if_changed_locked` helper, `hydrate_persisted_if_cold`, `query`, `query_bounded`, `record_run_token_usage`, `record_direct_event`, `background_loop`, `warm_up_cold`, `run_single_flight_scan`.
- Kept `scripts/ratchets.json` untouched per exact write scope and Stage 1 Batch/Train merge policy.

## Active Branches / SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `feat/ports-and-usage-service-monolith-splits` | 4 Rust monolith splits + devlog | `c99359dc7d` (code, 2026-12-29) |

## Verification Proofs
- Observed on `c99359dc7d`:
  - `scripts/disk-preflight.sh` -> ok (`693 GB` free, `kache 2.4.0` ready).
  - `cargo fmt --all -- --check` -> exit `0`.
  - `cargo clippy --locked --all-targets -p goat2-host-ports -p goat2-host-engines -- -D warnings` -> exit `0`.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ports -p goat2-host-engines` -> exit `0`:
    - `goat2-host-engines`: `524` unit tests + `3` (`claude_host_crash`) + `3` (`claude_host_crash_reaper`) + `1` (`native_default`) + `1` (`usage_ledger_sqlite_memory`) passed.
    - `goat2-host-ports`: `815` unit tests + `7` (`channel_provenance_conformance`) + `1` (`untrusted_json`) passed.
  - `cargo check --locked --workspace --all-targets` -> exit `0`.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test mcp_control_extended --test thread_actions --test vault_fence_starts` -> exit `0` (`13` + `74` + `1` passed).
  - `pnpm check:ratchets` -> exit `0`; `rust-file-lines-over-1000` dropped from `117 / 118` to `113 / 118` (4 files cleared), every modified/new Rust file `<= 779` lines.
  - `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 80 crates, 0 without a layer, 0 layer violations`.
  - `node scripts/audit-unwired-seams.ts` -> all 5 seams `PASS`.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
  - `git diff --stat -- crates/goat2-host-core/src` -> empty (`0` lines).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Independent C4 review (`antigravity` `gemini-4-hydrogen`, `thought_level: "high"`, `full-access`) on `c99359dc7d`: `0` P0/P1 findings (1 non-blocking P3 note below).
- `NOT RUN:` Full `cargo test --workspace` (scoped to `goat2-host-ports`, `goat2-host-engines`, `goat2-host` integration targets `mcp_control_extended`, `thread_actions`, `vault_fence_starts`, and full workspace `cargo check --all-targets` on Linux), macOS/Windows cross-OS builds (deferred to CI / Stage 2 train).

## Open Gaps
- **P3 (non-blocking follow-up):** `bundle_restored_bot_tab` (`crates/goat2-host-ports/src/thread_actions/receipts.rs:155-170`) and `peek_restore_bundle` (`crates/goat2-host-ports/src/thread_actions/receipts_ops.rs:321-334`) share a ~10-line contained-bundle read sequence (`validate_snapshot_dir` -> `canonicalize` -> `starts_with` -> `read` -> `from_slice`) that can be extracted into a shared helper in a follow-up cleanup.
