# Mobile media without JS Base64 copies, Pen body spill and upload progress

Stacked on #6363 (`goat/67ca567b`, base `07161e965d`). First commit `8949b22035`, then one review-fix commit.

Large photos and Pen request bodies used to pass through the JavaScript heap as Base64 strings. A 10 MB photo became about 13 MB of string, plus its JSON copy on the way to Rust. A Pen body could reach about 176 MiB of Base64 JSON. Several of these at once could push Hermes out of memory. Pen uploads also reported no progress until the end.

## Changes

- `apps/mobile/src/lib/composerImageFit.ts` reads only the image header it needs for dimensions through `File.open`. It renders scaled images to files and never asks the image manipulator for Base64.
- `apps/mobile/src/lib/composerImages.ts` keeps picked, pasted, captured and document images as file-backed attachments in the composer attachment folder. The temp-file cleanup from #6363 is unchanged. Picker copies and renders are deleted once copied, and a failed copy removes its owned file.
- `pickComposerDraftImages` (review fix) gives review comments a durable copy in the attachment folder. Review drafts used to hold the picker's cache file, which the startup sweep deletes after a day. `pickComposerImages` keeps its readable cache preview for the media studio, which reads the bytes right away.
- `apps/mobile/src/connection/penHttpTunnel.ts` writes request bodies over 64 KiB to a `pen-http-req-*` file in the cache and uploads that file. The file is deleted on success, error and abort. The cache trim removes any left by an earlier launch. Smaller binary bodies go to Rust as bytes through `uploadBytes`.
- Review fixes in the same file:
  - The owner fence is taken before the first await, so a body spilled while the account signs out is refused. Before the fix it was sent under the new account generation.
  - The body bytes are copied when the request starts, matching `fetch`.
  - Text bodies are measured after JSON escaping, so 48 KiB of control characters no longer exceeds the 256 KiB request cap in Rust.
- `crates/goat2-client-ffi/src/pen_http_media_ffi.rs` caps request JSON at 256 KiB and inline bodies at 64 KiB. It adds `upload_bytes` (a `Vec<u8>` argument) and `upload_with_progress`, both reporting through `PenHttpUploadProgress`. A panicking foreign listener is caught and counted.
- `crates/goat2-mobile-transport/src/svc/http_pool/conn.rs` streams file and byte bodies in 64 KiB chunks through `UploadProgressTracker`. It reports at most every 100 ms, after a byte delta of 1% of the body (between 4 KiB and 64 KiB), and always once at 100%. Empty bodies now report one final `(0, 0)` event after the response arrives (review fix). The brief named `goat2-client-core/src/http_pool/conn.rs`, but the pool lives in `goat2-mobile-transport` on this base.
- The iOS and Android `GoatPenRs` HTTP media bridges forward progress as `onPenHttpUploadProgress` events keyed by request id. `apps/mobile/src/lib/attachmentUpload.ts` turns them into a ratio that only moves forward. `penHttpMediaBackend.ts` removes a listener whose native registration throws.

The batcher crates are untouched.

## Evidence

- Mobile Vitest passed 130 files with 1,114 tests and 1 skip, covering composer images, files, temp files, the zero-copy suite, attachment upload, the Pen tunnel suites, incoming share, the `goat-pen-rs` module checks, review, media studio and state.
- The four new tunnel tests ran against the first commit's `penHttpTunnel.ts`. The retired-owner spill, buffer reuse and escaped-text tests failed there and pass with the fix. The inline retirement test passes on both and guards existing behavior.
- Rust passed `cargo test -p goat2-mobile-transport --lib`, `cargo test -p goat2-client-core -p goat2-client-ffi` and `cargo fmt --check`. That includes the throttle tests, the empty-body test and an FFI test that uploads bytes and a file over a real relay.
- `cargo clippy --workspace --all-targets -- -D warnings` stops in `goat2-pen-cli` (`verbs/mod.rs:115`, `unsupported` never used on Linux). This branch does not change that crate. The workspace passes with that crate excluded.
- Mobile typecheck, `pnpm lint:oxlint`, `pnpm check:ratchets`, `check-discipline` and `git diff --check` passed.

## Review

An independent review asked for changes with two P1 findings, the owner fence on spilled bodies and the review-draft cache file. Both are fixed above. Of the lower-priority findings, the empty-upload event, the caller buffer copy, the escaped-text size and the listener leak are fixed too.

Left for follow-up (P2):

- Incoming shares still read the original and fitted image as Base64 before the size check, and the legacy send path builds data URLs for up to the attachment limit at once.
- File-backed copies get a new UUID name, so attaching the same image twice is no longer recognized as a duplicate by content.

NOT RUN: iOS or Android simulator build, device memory profile, real upload progress on hardware.
