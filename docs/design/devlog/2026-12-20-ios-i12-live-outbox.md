# I12 live pending new threads

## Plan and audit

Verified that origin/goat2_nt_ios_i07_question_return at bddc112377d10061d7b95507ccaef5aa567888f1 contains d77ea64bdb1a4eec3fa8c98870e8d079c26c6036. Fast-forwarded goat2_b1_i12_live_outbox before editing.

- RN 262794c8b540d41b7e98e7ab45db5ce9149c32c6 uses apps/mobile/src/state/pending-new-tasks-model.ts:95–166 to hide sending creations and list queued ones, and state/threadOutboxRetryRequests.ts:5–6 for the exact exhausted-upload reason.
- I07 apps/mobile-ios/Sources/Protocols/LiveGoatCoreClient+NewTask.swift:164–269 writes new-thread entries to the native outbox. Read those entries across paired environments, preserve identities and payload metadata, and leave sender ownership with the bridge. Use the existing deferred and cutover wrappers without forcing startup.
- Exercise the live client, Unsent list and native bridge seam with focused SwiftPM tests. Check listing failures, stale actions, retry identity, notifications, duplicate suppression and locked startup. Keep UI and shared transport unchanged.
- Limit found by inspection at I07. crates/goat2-client-ffi/src/native_client_ffi/pipeline/inner.rs:80 creates a fresh ComposerOutboxHandle. Its in-memory store has no restart restore here. composer_outbox_ffi/outbox_types.rs:202–221 exposes status, attachment paths and last error without a typed upload wait reason. The iOS producer uploads immediately online and rejects offline attachments. Native retry requeues a failed entry in crates/goat2-client-core/src/outbox_delivery/mutations.rs:222–265. No iOS dispatcher for replaying queued start_thread uploads was found. Reported on the coordination board.

## Evidence and decisions

- Red bdb3b927e1. Seven I12 tests reported 12 failures including the unattached listing, missing refresh and false success on a stale delete. At c4ee5a3fb3 the listing worked, but the linked enqueue test still timed out without a workspace event. Replaced the I07 temporary assertion requiring a live throw with a two-scope listing check. The unavailable client still throws.
- a8ec640daf subscribes on the first unscoped read and drains the native outbox queue until wakes rearm. The linked test drives the real handle through dispatch, permanent failure using RN's exact error as test input, same-request retry and delivery. The final drain has zero pending changes and zero listener failures. No host upload is simulated as successful.
- Red against a8ec640daf. A new retry check found four failures for a missing reason, empty body, wrong date and unmarked requeue. At 5feec1467df38a802c42dac20bba0db563355b53 retry returns the queued entry without sending a follow-up. Cancellation invalidates the message cache. Deferred forwarding was already present at apps/mobile-ios/Sources/App/DeferredLiveGoatCoreClient+NewTask.swift:48–53. The gated capability now also requires completed cutover.
- Observed on 5feec1467d with SwiftPM and warnings as errors. The command below ran 37 standalone tests. Repeating with the host Swift bindings generated from goat2-client-ffi linked ran 38 including the native wake test. Both exited 0 with zero failures and no skips. Built the host library with cargo build --locked -p goat2-client-ffi and the workspace bindgen-cli generator. The generated Swift module targeted macOS 15. No generated files are committed.

```sh
swift test --package-path apps/mobile-ios --scratch-path target/i12 -j 6 -Xswiftc -warnings-as-errors --filter 'I12LivePendingOutboxTests|S8ThreadsPendingCreationTests|S8ThreadsPendingOutboxTests|S8ThreadsPendingServedTests|M3IntiOSLiveNewTaskTests|M3IntiOSRealHubTests/testAllFivePriorityRealHubPathsEndToEnd|M3IntiOSComposerConfigAndTitleSeedTests/testThreadPageFeedAndOutboxProjectMessageAttachmentsIncludingImageOnly|S8P8QueuedMessageLabelTests'
```

NOT RUN: full suite, simulator or device, CI, PR and landing per dispatch.
NOT RUN: process restart restoration and end-to-end failed upload replay. The native producer, persistent store and dispatch path described above are missing.
