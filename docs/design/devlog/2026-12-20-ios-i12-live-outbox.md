# I12 live pending new threads

## Plan and audit

Verified that origin/goat2_nt_ios_i07_question_return at bddc112377d10061d7b95507ccaef5aa567888f1 contains d77ea64bdb1a4eec3fa8c98870e8d079c26c6036. Fast-forwarded goat2_b1_i12_live_outbox before editing.

- RN 262794c8b540d41b7e98e7ab45db5ce9149c32c6 uses apps/mobile/src/state/pending-new-tasks-model.ts:95–166 to hide sending creations and list queued ones, and state/threadOutboxRetryRequests.ts:5–6 for the exact exhausted-upload reason.
- I07 apps/mobile-ios/Sources/Protocols/LiveGoatCoreClient+NewTask.swift:164–269 writes new-thread entries to the native outbox. Read those entries across paired environments, preserve identities and payload metadata, and leave sender ownership with the bridge. Use the existing deferred and cutover wrappers without forcing startup.
- Exercise the live client, Unsent list and native bridge seam with focused SwiftPM tests. Check listing failures, stale actions, retry identity, notifications, duplicate suppression and locked startup. Keep UI and shared transport unchanged.
- Limit found by inspection at I07. crates/goat2-client-ffi/src/native_client_ffi/pipeline/inner.rs:80 creates a fresh ComposerOutboxHandle. Its in-memory store has no restart restore here. composer_outbox_ffi/outbox_types.rs:202–221 exposes status, attachment paths and last error without a typed upload wait reason. The iOS producer uploads immediately online and rejects offline attachments. Native retry requeues a failed entry in crates/goat2-client-core/src/outbox_delivery/mutations.rs:222–265. No iOS dispatcher for replaying queued start_thread uploads was found. Reported on the coordination board.
