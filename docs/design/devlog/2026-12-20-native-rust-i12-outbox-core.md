# 2026-12-20 Native Rust I12 Outbox Durability & Upload Replay Core

- Branch: `goat2_native_rust_i12_outbox_core` (base `d77ea64bdb1a4eec3fa8c98870e8d079c26c6036`)
- Scope: Close board seq #74 shared Rust native wire gap in `crates/goat2-client-core` and `crates/goat2-client-ffi` while preserving backward compatibility with iOS (`4785e1db8efce7b3d8bb2ff2ef8ae682558060af`) and Android callers (`FfiNativeClientConfig` 6 fields, `FfiOutboxEnqueueRequest` 8 fields, `FfiOutboxEntryStatus` 5 variants, `FfiOutboxChange` 3 variants).

## Design & Wiring

- **Core (`crates/goat2-client-core/src/outbox_delivery/`)**:
  - Added `OutboxWaitReason` (`Offline`, `UploadRetryScheduled`, `UploadRetryExhausted`, `PlanUnavailable { machine }`, `DeliveryUncertain`, `ServerReason { message }`, `Conflict { message }`), `OutboxUploadedAttachment`, and `UPLOAD_RETRY_EXHAUSTED_MESSAGE`.
  - Extended `OutboxEntry` with `wait_reason`, `failed_attachment_paths`, `uploaded_attachments`, `upload_attempt_count`, and `lifetime_upload_attempts`.
  - Added versioned `OutboxPersistentSnapshot` (`OUTBOX_SNAPSHOT_SCHEMA_VERSION = 1`), `to_snapshot()`, and `from_snapshot()` with full structural validation, FIFO `sequence_order` / `acked_ledger` / `retired_attempted_request_ids` / `tombstone_floors` preservation, fresh per-process `socket_generations`, `is_editing` clearing, and `InFlight` -> `RetryScheduled`/`FailedPermanent` (`DeliveryUncertain`) restart recovery.
  - Added `record_transient_failure_with_reason`, `record_permanent_failure_with_reason`, `record_attachment_upload_failure`, `record_attachment_upload_succeeded`, `set_wait_reason`, `rebase_attachment_paths` (rebasing `attachment_paths`, `failed_attachment_paths`, `uploaded_attachments`, and `payload_json` `attachments[].filePath`), and monotonic `durable_version()`.
- **FFI & Atomic Persistence (`crates/goat2-client-ffi/src/composer_outbox_ffi/`, `crates/goat2-client-ffi/src/native_client_ffi/pipeline/inner.rs`)**:
  - Added `OutboxFileStore` (`persistence.rs`): zero open FDs at rest (`0xdead10cc` safe), `0600` same-directory temp file + `sync_all()` + atomic `rename` + Unix parent-dir `sync_all()`, 16 MiB cap, symlink refusal + post-open `fstat` `(dev, ino)` check, and transactional in-memory rollback on write failure.
  - Wired `MegazordInner::new` (`pipeline/inner.rs`) to `ComposerOutboxHandle::from_conversations_path` (sibling `composer-outbox.json` beside `conversations.sqlite`), quarantining corrupt or future-schema regular files to `composer-outbox.json.corrupt` instead of failing startup while keeping direct `ComposerOutboxHandle::open_persistent*` fail-closed.
  - Exported `FfiOutboxWaitReason`, `FfiOutboxUploadedAttachment`, `FfiOutboxError::Persistence`, `open_persistent`, `open_persistent_with_retry_policy`, `persistence_path`, `record_transient_failure_with_reason`, `record_permanent_failure_with_reason`, `record_attachment_upload_failure`, `record_attachment_upload_succeeded`, `set_outbox_wait_reason`, and `rebase_outbox_attachments`.

## Verification Receipts

- **Red-first proof**: `cargo test -p goat2-client-ffi --test native_client_outbox_persistence` failed prior to implementation (`left: 0, right: 1` on `native_client_persists_queued_and_failed_outbox_entries_across_restart`).
- **Green checks (post-C-Gate Round 2)**:
  - `cargo fmt --all --check` -> exit 0
  - `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` -> exit 0
  - `python3 scripts/check-layers.py --manifests` -> exit 0 (`74 crates, 0 without a layer, 0 layer violations`)
  - `cargo test -p goat2-client-core --lib` -> exit 0 (155 passed, 0 failed)
  - `umask 0077 && cargo test -p goat2-client-ffi --lib` -> exit 0 (135 passed, 0 failed; note: Linux default `0002` umask causes 8 unrelated `cloud_auth_ffi` tempdir permission tests to fail without `0077`)
  - `cargo test -p goat2-client-ffi --test native_client_outbox_persistence --test native_client_megazord --test native_client_lifecycle --test bindgen` -> exit 0 (5 + 4 + 20 + 1 = 30 passed, 0 failed; deterministic Swift & Kotlin UniFFI bindings verified)
- **Independent Neon C-Gate Review**:
  - Round 1: `BLOCK` (4 P1 findings: `payload_json` rebase desync, `is_editing` upload-failure fence, partial `failed_attachment_paths` unioning, corrupt/restore startup resilience; plus P2/P3 notes).
  - Round 2: `APPROVE` (all 4 P1s + P2-1/2/4 + P3-1..4 fixed and verified with regression tests; P2-3 inline fsync on Pen Tokio worker noted fix-forward).

## NOT RUN

- NOT RUN: iOS SwiftPM/Xcode or Android Gradle builds/simulators (Rust shared crate lane on Linux).
- NOT RUN: Full workspace `cargo test --workspace` or CI workflows (PR / trunk writes explicitly out of scope).
