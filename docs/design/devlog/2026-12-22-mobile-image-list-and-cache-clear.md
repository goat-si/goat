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
5. **A clear drops every saved card cursor and refuses new ones** until the app reports that a host sent all its cards again
   (`card_sync_restarted`). An open subscription would otherwise save a newer cursor over an empty card list. A hub's cursor also
   covers the machines behind it, so dropping only the cleared machine's cursor is not enough (review finding, P1).
6. **Vacuum in the store's own trim** (coordinator approved the change to `crates/goat2-client-cache/src/kv/writer.rs`). A background drain already
   waits for a trim and interrupts it at the deadline.
7. **Keep the React Native `hot-shell:v1` row.** That app lists it as disposable, but it also holds draft texts until they are
   imported (review finding, P2).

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
  - after the review, on `f647e39aba`: a hub's cursor survived clearing a machine behind it, `hot-shell:v1` was deleted, and 12
    rows of 1 MB were not credited to their machine.
- `cargo test -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi` with `umask 022`: on `1c99906597` 1293 passed, 0 failed.
  On `d5250e51c4` 1292 passed, 2 failed. Both are timing races that the baseline has as well. Alternating runs of the same
  tests, 150 each:

  | Test | `ecf48e4289` | `d5250e51c4` |
  |---|---|---|
  | `background_time_expiring_during_blocked_shutdown_reports_unsafe_until_closed` | 1 failed | 0 failed |
  | `shutdown_ends_a_held_call_and_refuses_every_later_one` | 9 failed | 13 failed |
- `cargo clippy` for the same crates with `--all-targets -- -D warnings`: clean.
- `check-discipline.ts` and `check-ratchets.ts`: 0 findings, and passed (134 of 134 files over 1000 lines).

- Independent review: round 1 on `f647e39aba` failed with one P1, round 2 on `1c99906597` passed with no P0 or P1. `d5250e51c4` applies the
  two follow-ups of round 2 and was not reviewed again.

## Open Gaps

- No native screen calls `machine_cache_sizes`, `clear_machine_cache` or `clear_all_caches`, or reads the image list, yet. The steps after a
  clear are in the doc comment of `clear_machine_cache`. On Android they include the `baseline:{machine}` rows of `cardsCursorStore`
  (`LiveGoatCoreClientRuntime.kt`), or cleared cards come back from there after a restart.
- If a machine id starts with another one and a colon, and that longer id has only conversation rows, clearing the shorter id
  removes those offline conversations too. Real ids do not look like this.
- A database made before incremental vacuum was turned on reuses its free pages but keeps its size.
- Android artifacts of a machine that has no other cached row are not found. They expire after 7 days.
- NOT RUN: Swift and Kotlin compile of the new bindings, a simulator or emulator, the full CI suite.
