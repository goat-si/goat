# 2026-12-29 — Native Mobile Track C UX Parity (`acceptAlways`, `autoReview`, `todo_list`)

## Goal & Scope

Deliver 1:1 Native iOS (SwiftUI) + Native Android (Jetpack Compose) + shared `goat2-client-core` UX parity for Track C:

1. **`acceptAlways` approval affordance**: Capability-driven projection and rendering on native thread approval cards across iOS and Android (matching Web's capability-driven behavior: shown only when host/engine `options` advertise `acceptAlways`, stripped on single-call `codeCellApproval`, localized across all 9 locales with zero hardcoded English while preserving custom engine rule labels verbatim).
2. **`autoReview` badge**: Tactile monochrome (`PHIL-01..07`, `INV-01`, `INV-07`) auto-review badges on thread list rows, thread detail headers (including iPad split view and pre-iOS 26), and work-log rows (`TurnItem.nativeItemRef.autoReview`: `approved` / `escalated` / `denied`, rejecting unknown tokens). Default is completely silent (`PHIL-02`) at `full-access` and for providers without an auto-review subagent (`muse`, `pi`).
3. **`todo_list` persistence & rendering**: Preserve full `steps` (`id`, `text`, `status` normalized across `completed`/`done` and `running`/`in_progress`/`inprogress`, `durationMs`) in `goat2-client-core` (`ProjectedTurnItem::TodoList` + `project_latest_todo_list`), expose `metadata.todoList` in `mobile_wire_ffi/thread_page.rs`, hydrate from persisted snapshots without requiring a separate `get_turn_item` RPC, protect newer `todo_list` entries from older paginated overwrites, and render structured inline checklists 1:1 in both iOS (`ThreadPlanChecklistView.swift`) and Android (`ThreadPlanSteps`).

## Architecture & Boundary Compliance

- **`crates/goat2-host-core/src`**: Untouched (`0` net lines).
- **Host/Client Frames**: Zero new `ClientFrame` or `HostFrame` variants; exact 92-frame router tests (`Beta20FfiWire3HostFramesTest`, `Beta24IntegrationWiringTest`, `Build21FfiWire3HostFramesDeliveryTests`) stay green.
- **Disjoint Boundaries**: Zero changes to `ProviderAccounts/`, Model Picker `providerSources`, or `AgentApprovals` Settings.
- **Inbox Parity**: `crates/goat2-client-core/src/inbox_requests/actions.rs` left untouched; `Build29InboxRulesTests.testAcceptAlwaysIsNeitherOfferedNorSentForAnApproval` and `Beta28InboxCoreTest.anApprovalNeverOffersToAllowForGood` remain green.
- **File Budgets**: All modified production `.rs` files <= 875 lines (limit 1,000), `.swift` <= 786 lines (limit 800), `.kt` <= 792 lines (limit 800); zero new production `.unwrap()`/`.expect(`.

## Key Files Changed

- **Shared Rust Core & FFI**:
  - `crates/goat2-client-core/src/feed_projection/approval_options.rs` (new, 76 lines)
  - `crates/goat2-client-core/src/feed_projection/todo_list.rs` (new, 160 lines)
  - `crates/goat2-client-core/src/feed_projection/turn_items.rs`, `log_lines.rs`, `requests.rs`, `mod.rs`, `tests_track_c.rs`
  - `crates/goat2-client-core/src/ingest/parser_cards.rs`
  - `crates/goat2-client-ffi/src/mobile_wire_ffi/thread_page.rs`, `thread_page_items.rs`, `remote_catalog_ffi.rs`
- **Native iOS (`apps/mobile-ios`)**:
  - `Sources/Features/Threads/Detail/ThreadAutoReviewBadgeView.swift` (new, 171 lines)
  - `Sources/Features/Threads/Detail/ThreadPlanChecklistView.swift` (new, 49 lines)
  - `Sources/Features/Threads/Detail/ThreadPendingRequestsView.swift`, `ThreadWorkActivityRowView.swift`, `ThreadTasksProgressBannerView.swift`, `ThreadHeaderToolbar.swift`, `ThreadDetailView.swift`
  - `Sources/Features/Threads/List/ThreadListModels.swift`, `ThreadRowView.swift`, `ThreadRowView+Slots.swift`
  - `Sources/Features/Threads/GoatCoreThreadFeedModels.swift`, `GoatCoreThreadChromeModels.swift`, `LiveGoatCoreClient+ThreadAndInbox.swift`, `LiveGoatCoreClientFrames+ThreadList.swift`, `LiveGoatCoreClientFeedProjection+CompletedItems.swift`, `LiveGoatCoreClientThreadPageProjection.swift`, `LiveGoatCoreClientThreadPageProjection+Helpers.swift`
  - `Resources/Localizable.xcstrings` (+295 lines, 5 keys x 9 locales)
  - `Tests/GoatMobileiOSTests/TrackCUXParityTests.swift` (new, unit + Light/Dark headless SwiftUI snapshot)
- **Native Android (`apps/mobile-android`)**:
  - `app/src/main/java/si/goat/mobile/features/threads/detail/ThreadAutoReviewBadge.kt` (new, 130 lines)
  - `app/src/main/java/si/goat/mobile/features/threads/ThreadApprovalPresentation.kt`, `LiveThreadRequests.kt`, `LiveThreadCardParser.kt`
  - `app/src/main/java/si/goat/mobile/core/models/GoatModels.kt`, `core/rpc/FeedRowFacts.kt`, `core/rpc/LiveGoatCoreClientItemParser.kt`, `core/rpc/LiveGoatCoreClientFeedParser.kt`
  - `app/src/main/java/si/goat/mobile/features/threads/detail/ThreadPendingApprovalCard.kt`, `ThreadHeaderBar.kt`, `ThreadRouteHeader.kt`, `ThreadOperationsController.kt`, `ThreadTasksProgressBanner.kt`, `ThreadWorkLogRows.kt`
  - `app/src/main/java/si/goat/mobile/features/threads/list/ThreadsListV2Models.kt`, `ThreadsListV2Partition.kt`, `ThreadsRowMetaComponents.kt`, `ThreadRowSlotLines.kt`
  - `app/src/main/res/values{,-de,-es,-fr,-ja,-ko,-pt-rBR,-ru,-zh}/strings_b29_l10n.xml` (+5 keys x 9 locales, 1,096 entries each)
  - `app/src/test/java/si/goat/mobile/TrackCUXParityTest.kt`, `TrackCUXParityRenderTest.kt` (new, unit + Light/Dark headless Robolectric Compose snapshot)

## Cross-Model Pre-PR Review (Claude Opus 5.6, high effort)

- **Round 1 (`3ea49c0411`) — `REQUEST_CHANGES` (4 P1s)**:
  1. `P1.1`: Android `ThreadOperationsController` changed `firstOrNull` to `lastOrNull` on newest-first `snapshot.items` -> restored `firstOrNull` (`selectLatestTodoItem`) and added 2-item unit test.
  2. `P1.2`: Android `FeedRowFactsStore.record` retained old `isRetrying`/facts on clear -> restored clean replace/clear semantics and isolated `recordAutoReview` + sequence-guarded `recordPlanSteps` into dedicated bounded maps; verified `Beta24FeedPlansPartsTest` green.
  3. `P1.3`: `cargo fmt --check` diffs -> formatted with `cargo fmt`.
  4. `P1.4`: Wired shared Rust `metadata.todoList` projection into both iOS (`ThreadProjectedTodoListCache`) and Android (`LiveGoatCoreClientFeedParser.parseThreadPage`), added `keepsListAcrossRuns` option to `ThreadPageProjectOptions`.
  - Also fixed P2s/P3s: merged `origin/goat2` (`3c6c14aea3`) resolving `Localizable.xcstrings` cleanly (+295 lines only), added iPad/pre-iOS 26 `.principal` header badge, iOS VoiceOver announcement, custom row slots support, and provider-scoping of `runtimeMode == "auto"` to Codex/Antigravity.
- **Round 2 (`31f5655c14`) — `APPROVE` (0 P0, 0 P1)**:
  - All 4 P1s verified resolved; also removed duplicate TalkBack announcement in `ThreadRowSlotLines.kt` (`P3.1`) and ran `pnpm check:parity` (`0 finding(s)`).
  - Recorded P2 follow-ups (deferred fix-forward): migrating both apps to read the Rust `todoList` selection exclusively (removing duplicate local selection) and aligning mobile carry-over rules with upstream `#7693` (which now carries unfinished lists across turns for all providers and displays auto-review decisions from all drivers).
- **Native UI Audit P1 Fix (post-PR #7719 `c52d1e2d503c`)**:
  - Replaced `providerInstanceId` substring matching (`contains("codex") || contains("antigravity")`) and default-`true` fallback across Rust (`parser_cards.rs`, `remote_catalog_ffi.rs`), iOS (`ThreadAutoReviewBadgeView.swift`, `LiveGoatCoreClientFrames+ThreadList.swift`, `LiveGoatCoreClientFrames+CardParsing.swift`), and Android (`ThreadAutoReviewBadge.kt`, `LiveGoatCoreClientUsageAndCatalog.kt`, `LiveThreadCardParser.kt`, `LiveGoatCoreClientCardsStore.kt`, `LiveGoatCoreClientFrames.kt`).
  - Strict resolution priority now matches `card.rs:121-128, 157-159, 562-572`: (1) explicit host signal (`autoReview` / `approvalsReviewer`), (2) exact driver resolved from the machine's `providers` list (`instanceId -> driver`), (3) `engineRef.driver` (plain string or `acpRegistry.agentId`). At `runtimeMode == "auto"`, only exact driver `"codex"` activates the badge; unknown drivers always return `false`.
  - Added dynamic re-evaluation when `providers` arrives after `cards` on both iOS and Android, and added regression tests across Rust, iOS, and Android covering `work`/`codex` -> `true`, `work`/`antigravity` -> `false`, `codex-lab`/`pi` -> `false`, and unknown -> `false` for both thread list and header.
- **Native UI Audit Round 2 Android P1 Fix (post-PR #7719 `7c19d8aacf56`)**:
  - Keyed `LiveGoatCoreClientCardsStore.autoReviewFactsByEnv` per transport bucket `(transportEnv, scopedId)` instead of a flat `scopedId` map, cleaned up per-bucket on `evictEnvCardStorageLocked`, remote `handleCardsReset`, and `removeCard`, and updated `LiveThreadCardParser.refreshAutoReview` to evaluate each bucket strictly from its own facts.
  - Added end-to-end `LiveGoatCoreClientCardsStore` regression tests covering all 4 `(arrival order x direct/hub mode)` combinations, direct removal fallback to hub, and hub remote reset isolation.

## Verification

- `cargo fmt --check`: PASS
- `cargo test -p goat2-client-core`: PASS (913 unit tests + all integration tests)
- `cargo test -p goat2-client-ffi --lib mobile_wire_ffi`: PASS (20/20)
- `cargo clippy --locked -p goat2-client-core -- -D warnings`: PASS (0 warnings)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- `apps/mobile-ios`: `swift test --filter 'TrackCUXParityTests|Wave8FLocalizationCompletenessTests|Build29InboxRulesTests|Build21FfiWire3HostFramesDeliveryTests'`: PASS (30/30, including Light+Dark headless SwiftUI PNG renders)
- `apps/mobile-android`: `./gradlew :app:testDevCutoverDebugUnitTest --build-cache` (`TrackCUXParityTest`, `TrackCUXParityRenderTest`, `Beta24FeedPlansPartsTest`, `Beta20FfiWire3HostFramesTest`, `Beta24IntegrationWiringTest`, `Beta28InboxCoreTest`, `Beta29LocalizationTest`): PASS (including Light+Dark headless Robolectric Compose PNG renders)
- `pnpm check:ratchets`: PASS (0 Swift/Kotlin files over 800 lines, 0 Rust files over 1,000 lines)
- `pnpm check:parity`: PASS (0 surface parity findings, 80 client parity pairs / 0 findings)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `NOT RUN:`: Live paired `GOAT Dev iPhone` Simulator / `goat-dev` Android emulator E2E run (screenshots captured via headless SwiftUI `ImageRenderer` at 3x 393pt and headless Robolectric Compose native graphics at xhdpi 411dp in Light and Dark from exact pushed head SHA, labeled headless per `AGENTS.md` section 8).
