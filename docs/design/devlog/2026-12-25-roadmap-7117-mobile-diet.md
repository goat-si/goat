# Mobile diet: one Rust rule set, smaller files, smaller library (#7117, #6844)

## Goal

The native apps keep one implementation of each non-UI rule, in `goat2-client-core`. The Rust library carries only what an app calls.
Nothing a person sees or does changes.

## Baseline & Audit Evidence

Baseline: `goat2` at 35f7f0c3a7 (2026-12-25). Observed on that commit unless a line says otherwise.

| Measure | iOS | Android |
|---|---:|---:|
| Production lines (`Sources`; `src/main` + `src/uniffiDirect`) | 491,787 | 469,526 |
| Test lines | 268,330 | 274,580 |
| Production files over 600 lines | 147 | 149 |
| Test files over 600 lines | 116 | 142 |
| Exactly repeated test declarations, lines that one shared copy would remove | 851 | 2,257 |

The repeats were counted by a scratch script that compares whole declarations of five or more lines after removing whitespace, comments and
access modifiers.

### Rules that exist more than once

1. **Search scoring of the composer menus.** Rust: `crates/goat2-client-core/src/composer_subagent/composer_scoring.rs`, exported as
   `composer_score_trigger_fields` and called by neither app. Copies: `ComposerTriggerRanking.swift:49-173`, a second Swift copy in
   `ComposerSlashCommandCatalog.swift:207-290`, and all of `ComposerTriggerScoring.kt`.
2. **Approval QR codes.** Rust: `crates/goat2-client-core/src/links/approval_qr.rs`, exported as `classify_approval_qr_payload` and called by
   neither app. Copies: `QrApprovalScanClassifier.swift` and `ApproveQrParser.kt`.
3. **Kotlin copies kept for test runs without the library.** They sit in `src/main`, so every release ships them, although their own comments say
   they run only when the library is absent: `SupervisorFallbackEngine.kt` (689 lines in the file), `PairingLinkParser.kt` (from line 166),
   `RustCloudAuthBindings.kt` (from line 240), `RustWave2SettingsAdapter.kt` (from lines 71 and 286), `RustWave2DiagnosticsRedactor.kt`,
   and parts of `ThreadBoardWireProjector.kt` and `ThreadInternalDeliveryParser.kt`.

### Library size

- Reported in `2026-12-24-android-beta27-ship.md`: 35,301,352 bytes for arm64-v8a.
- Profile `release-mobile`: `opt-level = "s"`, thin LTO, one codegen unit, `panic = "unwind"`. UniFFI needs unwinding, so `abort` is out.
- Every UniFFI export is a root that the linker keeps. A name search over both apps finds 368 of 1,414 exported functions and methods that
  neither app names. Some of those are named by `native/ios`, `native/android` or the smoke tests. The search cannot see a method that shares its
  name with another one, so 368 is a lower bound.
- The dependency tree holds `schemars`, `ts-rs`, `regex`, `toml` and two versions each of `hmac`, `digest` and `webpki-roots`. How much of them is
  in the linked library is not measured yet.

## Plan

Second version, after audit round 1. What changed and why is under Decisions.

**W1. One rule set.**
- Scoring: `rankComposerTriggerRows` and its neighbours in `ComposerTriggerRanking.swift`, and `ComposerTriggerScoring.kt`, call
  `composer_score_trigger_fields`. First the Rust fold changes to what both apps and the web do: decompose, drop U+0300 to U+036F, compose, lower case.
  It uses `icu_normalizer`, which is already in the lock file through `url`. Without this step "viet" would stop finding "Việt".
- `ComposerSlashCommandCatalog.swift` keeps its own scoring. Its numbers differ on purpose or by accident, and a test pins them (0.369 where Rust
  gives 0.279), so changing it needs a ruling. It is listed under Open Gaps.
- Approval QR: both apps call `classify_approval_qr_payload`. Two more functions get an export because callers need them alone: the external approval
  link check (`GoatDeepLink.swift:167` and `:325`) and the web origin check with its loopback option for tests. The adapters refuse a code that contains
  U+FEFF and a negative time before they call Rust, because the apps refuse those today and Rust would accept the first.
- One vector file runs in Rust, Swift and Kotlin. It holds every input class from the audit, and each one was first run against the old app code.

**W2. Kotlin fallbacks leave the release.** Only these six: supervisor, pairing link, cloud auth, preferences store, settings store, redactor.
- They move to a new folder, `src/coreStandIn/java`. The `uniffiStub` build compiles it into the app. A build with the library compiles it into the unit
  tests only, so tests such as `Beta19FfiWire1RuntimeShellHubTest` still compile in both.
- Code that releases run stays in `src/main`: `previewMergedNotificationsJson` with the merge below it, and all of `ThreadBoardWireProjector.kt` and
  `ThreadInternalDeliveryParser.kt`.
- A release whose library does not load gets, for each seam:

| Seam | Today | After |
|---|---|---|
| Supervisor | Kotlin engine dials | a binding that never dials, every computer reads as disconnected |
| Pairing link | Kotlin parser | the existing "Invalid or unsupported pairing link." |
| Cloud auth | Kotlin session manager | the existing `FfiCloudAuthException.SecretStoreFailed`, which callers already handle |
| Preferences, settings store | Kotlin store | default values in memory, and a write reports failure |
| Redactor | Kotlin rules | a fixed placeholder, never the original text |

  Each row has a test of the object a release uses then. The step before it, the caught `LinkageError`, has no test.

**W3. Smaller library.**
- An export is removed only when neither app, `native/`, a smoke test, `crates/goat2-client-ffi/tests/bindgen.rs`, the Gradle gate
  (`app/build.gradle.kts:142-387`) nor a planned lane names it. The audit counts 235 such names. The `thread_window` exports stay for SN-I3 and SN-A3.
- Functions that become dead code under Clippy are removed only if no test calls them. Otherwise they stay exported. No `allow(dead_code)`.
- Linker settings: safe identical code folding and fat LTO land only with a measured gain. Android packed relocations are measured but do not land here: they need
  a start on API 24, and no machine this work may use has that system image.

**W4. Smaller files.** The files that W1 and W2 touch end at 600 lines or fewer. Two more per platform, picked from the largest that no test reads
as source text and no other lane holds. Moves only, checked by comparing the moved text.

**W5. Shared test helpers.** Android: the in-memory secret store, window capture and Compose roots. iOS: the snapshot writers. The number of tests and the number of
assertion calls are compared before and after. The rest of the repeats stay for later work.

### Not touched

Push notifications, `GoatBotPageProjection*.swift`, `GoatBotReplyText.kt`, `apps/android-bridge`, the phone-use files, and the Korean string files.

### Checks

- `cargo test` and Clippy for both crates, `cargo fmt --check`, `check:ratchets`, `check:parity`, `scripts/check-layers.py`,
  `scripts/check-frontend-layers.py`, `check-discipline.ts`, `native/goat-pen-rs/scripts/check-apple-deps.sh`.
- Android unit tests with stubs, and with the real library, each against its own baseline on 35f7f0c3a7.
- Focused iOS tests with `-collect-test-diagnostics never`.
- The library as shipped: a minified release APK with the new arm64-v8a or x86_64 `.so` starts on the shared emulator, opens a thread and makes a Rust call.
- Size: stripped arm64-v8a bytes before and after, from the same machine and command.
- Light and Dark screenshots of the changed screens from the final head, because both apps change at run time.

## Decisions

- 2026-12-25: remove exports, keep functions. Deleting them would also delete Rust tests, which the task forbids.
- 2026-12-25, audit round 1 (independent, claude-opus-5-6 high, reading only) on 8114098b96: FAIL with 0 P0, 7 P1 and 7 P2. All seven P1 were checked in
  the code and accepted: the Latin-only fold, the slash catalogue's own numbers, the unexported link check, release code in the W2 list, the
  undefined behaviour without a library, 43 names in the Gradle gate, and no check that loads the shipped library.
- 2026-12-25: the audit advised leaving all further file splits and most helper sharing to a later pull request. The assignment asks for both, so a small,
  mechanical part stays in.

## Verification Proofs

- 2026-12-25, audit round 2 on 4d128836e0: PASS, 0 P0 and 0 P1. Its P2 notes are taken into the work: names pinned by any test of the FFI crate keep their export,
  a leading U+FEFF answers "not an approval code", a preference patch succeeds in memory without the library, a default settings snapshot is never
  sent to a computer, and shared types stay in `src/main`.
- iOS scoring, old Swift code against the new stand-in, 180,000 random cases in a scratch program: ASCII 60,000 and international text 60,000 with 0 differences.
  With emoji 2,974 of 60,000 scores differ, because iOS counted Unicode scalars where Android and Rust count UTF-16 units. Six of them went from no match
  to a match: the old code missed a Korean initial next to a joined emoji. This is a small change a person could see on iOS.
- Scoring vectors (61): 6 failed on the old Rust rule (Vietnamese, Japanese, Greek, `ø`), 0 after the fold change. Approval vectors (102): Rust, the Swift and
  the Kotlin stand-ins give the answers and refusal reasons of the old Swift classifier in all of them.
- Rust, both crates: 1,578 tests before (4d128836e0, Linux), 1,580 after with the two new vector tests, 0 failed. Clippy with `-D warnings` clean.
- iOS, stand-ins, simulator, 8 test classes: 96 passed. Android, stubs: baseline 5,421 unit (24 skipped) and 727 Compose tests (1 skipped), 0 failed.
- iOS files split between top-level types, each original line found again exactly once: `PullRequestCandidatePickersView` 780 lines into 191, 199, 209 and 184,
  `GoatCoreThreadFeedModels` 785 into 342, 230 and 215, `SettingsBotSettingsModels` 783 into 398 and 387. Swift files over 600 lines still in the app: 143.
- iOS test helpers: one `write` in five thread feed tests and one `render` in four Settings tests, all exact copies, now live in
  `SnapshotRenderingSupport.swift` (66 lines). The nine files lost 213 lines and gained 9. Test functions: 7,193 before and after. The written assertion
  calls drop because the copies are gone. Every test still runs the same checks, and a failure now points at the calling test. The nine
  classes ran on the simulator with PNG output on: 20 tests, 0 failed, 32 feed and 90 Settings images written.
- Android, the six Kotlin stand-ins moved to `src/coreStandIn`. They moved as text, except about ten lines
  of the supervisor that lost their `!!` with the same behaviour. Release sources (`src/main`) against 35f7f0c3a7: 651 lines added, 2,229 removed. Test functions 6,284
  before and 6,297 after, assertion calls 36,144 and 36,179. `ThreadUiState.kt` 792 lines into 596 and 227, `ThreadsViewModelProjection.kt` 694 into 540 and 172.
- Android, stubs, whole preview suite after the merge: 5,432 unit tests (24 skipped) and 727 Compose tests (1 skipped), 0 failed.
- Android with the real library of this Mac, 657 tests around the moved code: 208 fail, 646 with 207 failures on the base sources. No test that passes on the base
  fails here. Almost all of them stop at "vault namespace is already bound": the library keeps one registry per process and these tests open it many times. CI runs
  this suite with the stand-ins only. The new settings test passes alone, and the four shared vector tests pass with none skipped. The whole suite does
  not end in this mode, a bot face test loops, so it was stopped.
- Already red on 35f7f0c3a7: `ThreadsRenderTest`, `ThreadsRosterAndEmptyRenderTest` and `WorkspaceNavigationRobolectricTest` of `contactSheetPreviewDebug`, with the
  same messages. Not touched here.
- After the merge with goat2 at e1b432fe3f: Rust 1,580 passed, 0 failed, Clippy and `cargo fmt --check` clean, and the iOS and arm64 Android libraries built with
  `build-goat-pen-rs.sh`.
- iOS with the real library, simulator: the four shared vector tests pass. Of 301 tests in the 34 files that use deep links, approval codes or the
  composer ranking, 298 pass, 2 are skipped and 1 fails: `SealedPushTests.testAnOpenedAlertShowsWhatThePhoneAllows`. It fails with the same message on the Swift
  sources of 35f7f0c3a7 with the same library.
- Release APK (preview, minified, arm64, no push, local debug key) on Android 15: starts cold in 1.2 s, no crash, and maps `libgoat2_client_ffi.so`. The APK stores the
  library uncompressed, so it shrinks by the same 829,424 bytes.
- Android dev app with the real library, paired with a scratch host of `mobile-paired-e2e.ts`: pairing, a seeded thread and the ranked composer picker work, Light and Dark.
  GOAT Phone Use refused every read and tap on this emulator (`transport_error`), so `adb` did the input and the captures.
- iOS dev app with the real library, paired the same way: pairing, a seeded thread and the `@` picker with the shared ranking work, Light and Dark. Its `/` commands
  still use their own scores, see Open Gaps.
- After the fixes of the final review: the six shared vector tests pass with the real library and with the stand-ins, the two Rust golden files pass, and the Android
  preview suite has 5,434 unit tests (24 skipped) and 727 Compose tests (1 skipped), 0 failed. The release APK was started before those fixes, not after.

NOT RUN: a physical phone, Android 7 (API 24), the other three Android ABIs, an APK built from the base code for comparison, the whole iOS suite, `ci:mobile`.

### What fills the library

Measured on the stripped macOS arm64 build of 038974b604 (35,939,976 bytes, `release-mobile`). It is the same Rust code as the Android library, but it is not
the Android number.

- Machine code is 26.8 MB of it. By crate name in the symbols: `serde` 22.3%, `goat2_contracts` 15.5%, C code and unnamed 12.7%, `goat2_client_core` 9.8%,
  `serde_core` 7.5%, `goat2_client_ffi` 4.4%. Inlined code counts for the crate that holds it, so these are estimates.
- The suspected extra crates are small: `regex` with `aho_corasick` about 1.5%, SQLite 1.4%. No symbol group of `schemars` or `ts-rs` showed up among the largest.
- Most of the weight is generated JSON decoding. Serde first buffers a tagged or untagged message and then decodes the buffer, once per type: 1,130 copies of
  `visit_content_map` alone take 2.4 MB. Making the wire types cheaper to decode is the way to a large cut. It changes how messages are read, so it needs its own
  issue and tests and is not part of this work.

### Library size

arm64-v8a, NDK 27.1.12297006, `release-mobile`, 16 KB pages, `llvm-strip --strip-unneeded`, one machine and one command. "Before" is the Rust code of 4d128836e0,
the same as 35f7f0c3a7.

| Build | Stripped bytes | gzip -9 | Build seconds | Kept |
|---|---|---|---|---|
| Before | 37,034,672 | 13,756,854 | 298 | |
| 202 exports removed | 36,205,248 | 13,456,458 | 680 | yes |
| and `--icf=safe` | 36,205,240 | 13,456,470 | 536 | no, 8 bytes |
| and fat LTO | 31,780,432 | 14,047,834 | 913 | no |

- Kept: 829,424 bytes less, 2.2%. The compressed library is 300,396 bytes smaller. The new Unicode tables are part of the new number.
- Fat LTO takes 4.4 MB more off the installed library, but the compressed one grows by 0.6 MB and the build takes longer. The rule for this work was a clear gain
  for both install and download without a slower build, so it stays off. It is one line in `Cargo.toml` if the installed size matters more.
- The build seconds come from a shared machine with other work on it. Use them only as a rough guide.
- `opt-level = "z"`, macOS arm64 only: 23.8 MB where the kept code has 35.9 MB. Thread page projection, message frames, markdown and scoring took 1.5 to 1.9 times as
  long, with the same output. Not used. Fat LTO in the same test was equal to 5% faster.
- `z` for the three GOAT crates alone gave 25.4 MB, but that library did not load on macOS (misaligned symbol strings), so its speed is not measured. Not used.
- Packed relocations are not built: all relocations together take 0.77 MB.

### Exports removed on 2026-12-25

202 of 1,416 functions and methods of `crates/goat2-client-ffi/src` lost `#[uniffi::export]`. Their Rust code and tests stay. No Swift, Kotlin, Gradle,
script, C or header file and no pinned name in a test of the crate mentions them. A method that shares its name with a used one counts as used.
Kept on purpose: `thread_window_ffi.rs` (SN-I3, SN-A3), `inline_marks_ffi.rs` (new today), and `project_cloud_preflight_json` and
`pen_http_fetch_media_cache_dir`, which Clippy would call dead code. To use one of these again, move it back into the exported block.

- `bot_face_ffi.rs`: set_hover
- `cache.rs`: verify_consistency
- `cache_shell_ffi.rs`: cards_apply_delta, cards_delete, cards_get, cards_upsert, fts_rebuild, fts_search, fts_verify_integrity, kv_delete_namespace,
  kv_get_batch, kv_purge_expired, kv_set_batch, kv_stats, legacy_import_confirm_cleanup
- `composer_outbox_ffi.rs`: begin_uncertain_outbox_check, discard_uncertain_outbox_entry, finish_uncertain_outbox_check,
  list_uncertain_outbox_deliveries
- `composer_outbox_ffi/handle.rs`: drain_composer_changes, edit_outbox_entry_before_send, persistence_path, record_permanent_failure_with_reason,
  record_transient_failure_with_reason, set_draft_context, set_tombstone_floor, submit_draft_to_outbox
- `domains_mvp_ffi.rs`: mvp_default_drain_batch_bytes
- `domains_parity_ffi/artifacts.rs`: build_delete_frame, build_get_frame, build_list_frame, build_paged_read_rpc, build_pin_frame,
  build_read_text_frame, build_rename_frame, build_restore_frame, build_star_frame, get_detail_envelope, pin_toggle_envelope, project_list_envelope,
  project_thread_artifacts_envelope, slice_cached_text_envelope, stats_envelope
- `domains_parity_ffi/conversation_find.rs`: close_find_json, consume_auto_reveal_json, find_in_thread_state_json, in_thread_snapshot_json,
  open_find_json, select_find_match_json, step_find_json, update_find_entries_json, update_find_query_json
- `domains_parity_ffi/live_view.rs`: build_acquire_control_request, build_release_control_request
- `domains_parity_ffi/memory.rs`: cancel_mutation, fail_mutation, pending_mutations, search_state
- `domains_parity_ffi/notes.rs`: active_conflicts, all_tags, build_create_request, build_save_draft_request, build_save_request, filtered_notes,
  hydrate_catalog, persistence_path, remove_remote_note, upsert_remote_note
- `domains_parity_ffi/usage_queue.rs`: build_subscription_frame_json, build_thread_queue_frame_json, build_vcs_memory_frame_json,
  supported_wire_frame_types, usage_project_widget_summary_json, usage_queue_build_wire_frame_json
- `domains_parity_ffi/wake.rs`: default_parity_drain_batch_bytes
- `engine.rs`: apply_text_append, observe_cursor, record_transport_activity, retain_account_generation, set_line_window
- `indexes.rs`: child_cards, child_cards_page, child_cards_summary, clear_follows, clear_shell_cards, forget_bot, has_pending_notifications,
  held_cards, remove_shell_cards, replace_followed_threads, thread_followers, unfollow_thread
- `lib.rs`: change_overhead_bytes
- `mobile_ui_contracts_ffi.rs`: wcag_contrast_ratio_hex
- `mobile_wire_ffi.rs`: wire_is_placeholder_reply, wire_resolve_thread_target, wire_validate_pen_http_request, wire_validate_phone_http_route
- `native_client_ffi/handle.rs`: flush_coalesced, ingest_raw_batch, pump_supervisor_commands, reset_ffi_metrics
- `notifications_ffi/handle.rs`: evaluate_live_activity, get_push_registration, list_all_push_registrations, list_push_registrations_for_device,
  route_tap
- `pen_direct_hints_ffi.rs`: forget_nodes, forget_nodes_stored_before, wait_loaded
- `pen_http_media_ffi.rs`: close_idle_for_node, commit_owner_retirement, fault_counts, owner_generation, sweep_owner
- `pen_http_media_ffi/records.rs`: pen_http_compiled_relays
- `pen_http_media_ffi/spill_sink.rs`: callback_faults, in_memory_bytes, is_spilled, write_chunk
- `pen_http_media_ffi/spill_source.rs`: callback_faults, read_next_chunk, default_media_spill_source_config
- `pen_http_media_ffi/spill_types.rs`: default_media_spill_sink_config
- `pen_outbox_ffi.rs`: commit_downlink, recipient_public_key
- `pen_sleep_ffi.rs`: pen_sleep_ack, pen_sleep_post_json, pen_sleep_release_delivery, pen_sleep_release_lease, pen_sleep_seal,
  pen_sleep_set_lease_duration, pen_sleep_set_require_auth, pen_sleep_stop
- `pen_transport_ffi/mod.rs`: pen_node_id_from_sign_pub, pen_noise_pub_from_key, pen_sign_pub_from_key
- `pen_transport_ffi/progress.rs`: inbound_progress
- `row_batch_ffi.rs`: apply_change_batch, apply_index_notifications, issued_revision, refresh_cards, seed_streams
- `rpc_ffi.rs`: expire_deadlines, handle_ingress_frame
- `secret_seal_ffi.rs`: pen_node_id_of_sign_pub
- `shell_store_methods.rs`: put_kv_batch
- `steer_order_ffi.rs`: item_seen_key, send_seen_key, with_first_seen
- `supervisor_ffi/handle.rs`: catalog_entries, export_direct_hints_json, import_direct_hints_json, set_client_surface, set_network_connectivity,
  set_tab_visible, subscriptions_frozen, update_direct_addresses, update_host_health
- `thread_control_ffi/tool_visibility.rs`: tool_call_visibility_from_setting, tool_call_visibility_setting, tool_visibilities_json, tool_visibility,
  tool_visibility_json
- `thread_control_ffi/turn_compaction.rs`: compact_before_send, compaction_state, format_token_count, is_compact_command, resolve_idle_compaction,
  resume_compaction_dismissed
- `thread_control_ffi/turn_state.rs`: present_provider_wait, provider_starting_label, resolve_follow_up_mode, resolve_run_stop, steer_block_reason
- `thread_session_ffi.rs`: parse_child_wake, project_thread_steer_cut_attempts
- `thread_session_ffi/handle.rs`: drain_activity_changes, process_expired_snoozes, set_settled, unsnooze_item
- `workspace_ffi/mod.rs`: drain_changes_default, get_session_snapshot, query_threads, remove_session_item, remove_thread, resolve_pending_approval,
  resolve_pending_ask, set_active_tab, set_active_thread, set_group_scratch_projects, set_project_archived, set_project_grouping_mode,
  set_project_pinned, set_tab_frozen, set_thread_folder, set_turn_status, upsert_pending_approval, upsert_pending_ask, upsert_session_item,
  upsert_thread, workspace_default_drain_batch_bytes
- 2026-12-25, final review of afe87e48b1 (independent, claude-opus-5-6 high, reading only): PASS, 0 P0, 0 P1, 1 P2, 4 P3. All five are fixed. The P2 was real: half an
  emoji in the composer made the Android bindings throw `MalformedInputException`. Now it matches nothing, and an approval code with such text is refused. A clock too
  large for milliseconds now makes a code expire. Both have a test that failed before the fix with the real library.

## Open Gaps

- `ComposerSlashCommandCatalog.swift` scores slash commands with its own numbers. Someone has to decide whether iOS keeps them or takes the shared ones.
- Android packed relocations wait for a start on API 24.
