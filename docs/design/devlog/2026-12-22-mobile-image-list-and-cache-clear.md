# Mobile: one image list per work item, and per-machine offline cache clearing

## Goal

- iOS and Android show the same images for a tool call: screenshots the host kept, inline images, and image files the agent
  looked at.
- A person can see how much offline data each machine takes on the phone and clear it for one machine or all of them, without
  losing anything only the phone has.

## Baseline & Audit Evidence

Baseline `ecf48e4289` (`goat2`, 2026-12-22).

- Observed: the host replaces an image it can serve from the workspace with
  `{"type":"image_omitted","reason":"viewed_image_path_present","viewedImagePath":…}`
  (`crates/goat2-host-ports/src/core/tool_images.rs:176-188`). The mobile parser ignored that block and returned its JSON as the
  tool's output text.
- Observed: `crates/goat2-client-ffi` has no SQLite dependency outside tests, so cache clearing builds on the calls of
  `goat2-client-cache`.
- Observed: the trim of `shell-store.sqlite` never ran an incremental vacuum, so deleted rows left the file at its old size. The trim of
  `conversations.sqlite` did.
- Observed: `shell-store.sqlite` holds unsent notes and bot messages, drafts and the machine catalog next to cached rows.
  Android stores cached artifacts with the durable flag, and imported rows of unknown content carry the volatile flag. So the
  flag does not say what may be deleted.

## Decisions

1. **Extend the existing image record.** `output_images` and `images` are the one list. Each image has a source (attachment, inline, viewed
   file) and a state (loadable, waiting for the tool, waiting for `get_turn_item`). No native app read these records yet.
2. **A path is used only when the output holds no image.** A screenshot the host kept is then never listed twice. This follows
   the web client (`packages/client-runtime/src/work-log/presentation.ts:536-600`).
3. **Delete from a fixed list of rows.** `crates/goat2-client-ffi/src/shell_store_methods/machine_cache.rs` names every kind of row it
   removes. Unknown rows stay, whatever their flag says.
4. **Export on `NativeClientHandle`.** That handle owns both databases and the write queue, so a clear runs after queued card writes and
   before the next one.
5. **Refuse a cleared machine's card cursor until the app starts over.** An open subscription would otherwise save a newer cursor over an
   empty card list, and the thread list would miss cards after a restart.
6. **Vacuum in the store's own trim** (coordinator approved the change to `crates/goat2-client-cache/src/kv/writer.rs`). A background drain already
   waits for a trim and interrupts it at the deadline.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_wave22r_r4_images_cache_ffi` | Wave 22-R lane R4 | this entry | see the branch |

## Verification Proofs

Linux, targeted crates only.

- Red first, each on the old or a deliberately unsafe behaviour:
  - images: 4 of 5 new tests failed, one of them on the raw `image_omitted` JSON shown as text.
  - vacuum: the file stayed at 4251648 bytes after its rows were deleted.
  - clearing with the `note_outbox` rows included: `unsent note of mac`, 0 instead of 1, for both calls.
  - clearing without the cursor rule: the later cursor was saved.
- `cargo test -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi`: PENDING_TESTS
- `cargo clippy` for the same crates with `--all-targets -- -D warnings`: PENDING_CLIPPY
- `check-discipline.ts` and `check-ratchets.ts`: PENDING_RATCHETS

## Open Gaps

- No native screen calls `machine_cache_sizes`, `clear_machine_cache` or `clear_all_caches`, or reads the image list, yet. After a clear the app
  must call `clear_card_sync_cursor`, drop its cursor in memory and subscribe to the machine's cards again.
- A database made before incremental vacuum was turned on reuses its free pages but keeps its size.
- Android artifacts of a machine that has no other cached row are not found. They expire after 7 days.
- NOT RUN: Swift and Kotlin compile of the new bindings, a simulator or emulator, the full CI suite.
