# Bot Chat Blank History / Bare-Pages Fix & Exhaustive Cross-Surface Pagination Audit

- **Date:** 2026-12-29
- **Class:** C3 (Cross-Surface — Host Rust + Web/Desktop + iOS + Android)
- **Base SHA:** `2123945b075ace082fb868b45d768a415a0eab23` (`origin/goat2`)
- **Independent C-Gate Review:** `PASS` (0 P0/P1 defects; P2 fix-forward polish applied)

## 1. Problem Statement

Live GOAT 2 users reported on both Desktop and Mobile that once 8+ pages (500+ lines) of background backup/audit/watchdog/tool logs accumulated after a real Bot Chat reply (e.g. a 19:16 status report):

1. Opening Bot Chat displayed a blank void (Desktop) or false empty chat state (iOS/Android) even though full conversation history remained persisted in the thread store.
2. Scrolling up through long Bot chats froze permanently or hit a bare-page cliff (`MAX_BARE_PAGES = 8` on Android, `maxPagesWithoutRows = 12` on iOS, `oldestEntryId`-only re-arm on Web).

A follow-up exhaustive audit (`전수조사`) also checked regular coding threads, subagent threads, side chats, forked inherited history, `Cmd+F` search, Inbox/Dock open-request backfills, Bot Chat export, and list/feed pagers for the same defect class.

## 2. Architecture Decision (Research Gate)

Two host designs were compared before editing:

- **Option 1 (Chosen): Bot-visibility-aware fresh replay & settled hidden latest-turn folding in `goat2-host-ws` (zero wire schema change; contiguous raw `read_page` preserved) + escalating client bare-page bridging.**
  - Keeps `goat2-contracts` untouched (+0L), preserves `BotChatExportDialog` and `newestSeqGapBefore` contiguous-line invariants, stays strictly under `#[schemars(length(max = 50))]` on `folded_turns` and under client `trimLiveLines` caps (`1,200` desktop < `1,500` Web; `500` compact < `600` Mobile), and bumps `REPLAY_RULE` (`4 -> 5`) so cached blank bot threads auto-refresh.
  - Client-side escalating bare-page bridging (`100 -> 200 -> 400 -> 500`) guarantees older hosts and deep historical hidden stretches work seamlessly across Web, iOS, and Android.
- **Option 2 (Rejected): Skipping hidden lines in `read_page` (2A) or adding wire-level `ReadPage.foldSettledTurns` (2B).**
  - Option 2A breaks `newestSeqGapBefore`, `BotChatExportDialog`, and shared `ThreadView.lines`.
  - Option 2B adds broad contract/codegen/peer-router churn while older hosts still ignore unknown `ReadPage` fields, so clients would still need bare-page bridging anyway.

## 3. Changes Applied

### Host Rust (`crates/goat2-host-ws`, +0L in `crates/goat2-host-core/src`, +0L in `crates/goat2-contracts`)
- `crates/goat2-host-ws/src/ws/replay_fold.rs`:
  - Added conservative `is_bot_visible_line` classifier aligned with `botChatRows.ts`, `botChatText.ts`, and `GoatBotCleanView.kt`.
  - Added `fold_settled_turns_for(lines, is_bot)` enforcing `MAX_FOLDED_TURNS = 50` and folding the latest turn on `ThreadKind::Bot` threads only when settled (`RunFinished` + `Checkpoint`) and containing zero bot-chat-visible lines. Non-bot threads keep unchanged semantics.
  - Extended `FoldCharge::after_checkpoint_for(is_bot)` to zero out bot commentary/partial-answer items during backward scan accounting.
- `crates/goat2-host-ws/src/ws/replay.rs`:
  - Bumped `REPLAY_RULE` from `4` to `5`.
  - Updated `scan_fresh_tail_for` so `ThreadKind::Bot` counts visible turns toward `budget.max_turns`, bounded by `budget.max_bytes`, `DESKTOP_BOT_MAX_KEPT_LINES = 1_200` / `COMPACT_BOT_MAX_KEPT_LINES = 500`, `MAX_FOLDED_TURNS = 50`, and `BOT_EMPTY_SCAN_FACTOR = 16` while `visible_turns == 0`.
  - Updated `local_page` (`max_bytes: None`) to skip all-`Parsed::Unknown` pages via `read_page_cursor` so desktop `read_page` and `BotChatExportDialog` never stall on `lines: [], hasMore: true`.

### Web / Desktop (`apps/web/src/`)
- `apps/web/src/components/chat/timelineEarlierHistory.ts` & `useEarlierHistoryPrefetch.ts`: Added optional `progressKey` (`oldestSeq:hasOlder:inheritedCursor`) to `EarlierHistoryGate` so bare pages with 0 new `TimelineEntry`s re-arm upward-scroll prefetch across all timelines.
- `apps/web/src/components/chat/MessagesTimeline.tsx` (+ `apps/web/src/timeline/rowsFilter.test.ts`): Added `progressKey` to `MessagesTimelineHistoryControls` and fixed the `openingFirstEntryId` deadlock where prepended visible rows were sliced away when `!findListReady && openingStart > 0 && filteredRows.length === 0`.
- `apps/web/src/bot-home/useBotHistoryBridge.tsx` & `apps/web/src/app/BotChat.tsx`: Implemented `useBotHistoryBridge` via `useSyncExternalStore` (zero `useEffect` hooks, zero React Compiler bailouts) to auto-bridge bare hidden-only pages on open and scroll-up (`100 -> 200 -> 400 -> 500`, up to `12` pages / 5,200+ lines per burst) and render `BotBareHistoryFallback` (calm loading spinner or 44px monochrome "Load earlier" / Retry button) — never a silent blank void. Kept `BotChat.tsx` at 993 lines (<= 1,000 ratchet).
- Exhaustive audit sister fixes:
  - `apps/web/src/timeline/V1ThreadTimeline.tsx`, `apps/web/src/components/chat/useThreadFindNavigation.ts`, `apps/web/src/timeline/ThreadFind.tsx`: Keyed find paging on `progressKey` and `inheritedCursorKey` so `Cmd+F` never stalls on bare pages or forked inherited page 2+.
  - `apps/web/src/threads/thread-mode/ThreadColumn.tsx`: Guarded Side Chat empty placeholder with `&& !thread.hasOlder`.
  - `apps/web/src/requests/useDock.tsx` & `apps/web/src/inbox/InboxDecisionDetail.tsx`: Gated `#7221` open-request paging on live connection and `!pageReqId && !pageError`, tracked `(oldestSeq, inheritedCursor)`, and raised page size to `250`.

### Android (Strictly non-excluded files only; +0L in `GoatBotFull*.kt` and sibling thread UI/VM files)
- `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveThreadOlderPages.kt`: Added optional `maxPageLimit` (default `500`) and `hasVisibleItem` predicate; escalated `limit` (`* 2` up to `500`) across bare pages while honoring `PAYLOAD_TOO_LARGE` / `RPC_OUTCOME_UNKNOWN` downshift; raised `MAX_BARE_PAGES` from `8` to `24`; returned `CoreActionResult.Unavailable` instead of false `Accepted` when `restarts >= MAX_RESTARTS`.
- `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/LiveGoatBotThreadPages.kt`: Added `isBotChatVisibleItem` aligned with `GoatBotCleanView`; auto-bridged bare tails during `open()` when `hasMore` is true and 0 bot-visible items loaded; escalated `loadOlder()` up to `500` lines/page and stopped mapping valid bare-page cursor progress to `M4CServiceError.Offline`.
- `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveThreadOpenLoader.kt`: Added `maxBytes = 512 KiB` and `PAYLOAD_TOO_LARGE` fallback (`30 -> 10 -> 1`) to initial thread open `read()`.
- `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/LiveInboxCards.kt`: Raised `MAX_OLDER_PAGES` from `3` to `8`.

### iOS (`apps/mobile-ios/Sources/`)
- `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotFullViewModel+OlderHistory.swift`: Raised `maxPagesWithoutRows` from `12` to `24` (11,200+ lines per burst) and stepped `oldestSeq = beforeSeq - 1` on `older.hasNoLines` instead of silently setting `hasMoreHistory = false`.
- `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotFullViewModel+Outbox.swift`: Auto-triggered `loadOlderHistoryUntilRowsShow()` in `loadChat` when `rows.isEmpty && hasOlderHistory`.
- `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotChatView.swift` & `GoatBotChatView+OlderHistory.swift`: Guarded `showsEmptyChat` against `hasOlderHistory || isLoadingOlderHistory || olderHistoryError != nil`; kept `showsOlder` visible even when `rows.isEmpty`; wired Find bar `onLoadOlder` to `loadOlderHistoryUntilRowsShow()`; updated `wantsOlderHistory` to auto-load when `isEmpty`.
- Exhaustive audit sister fixes:
  - `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadFeedPlaceholderView.swift`: Guarded both `loadedContent(for:)` and `hiddenContent(for:rows:)` with `!detail.hasMoreHistory` so coding threads, subagents, side chats, and forks never unmount `ThreadFeedScrollView` when older history exists.
  - `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadDetailViewModel+OlderHistory.swift`: Raised `maxPagesWithoutRows` from `12` to `24` (and updated `Build26ScrollUpPaginationTests.swift` fixture `8_000 -> 14_000`).
  - `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadDetailView.swift`: Wired Find bar `onLoadOlder` to `loadOlderHistory(limit: 500)`.
  - `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadHistoryJump.swift`: Escalated jump `limit` (`100 -> 200 -> 400 -> 500`).
  - `apps/mobile-ios/Sources/Features/Inbox/LiveGoatCoreClient+InboxRequests.swift`: Escalated `limit` (`100 -> 200 -> 400 -> 500`) and raised `olderPages` cap from `3` to `8`.

## 4. Similar Surfaces Exhaustive Audit Table

| Surface | File:Line | Vulnerable | Status / Fix Applied or Why Safe |
|---|---|---|---|
| Host Bot Chat fresh replay (15+ hidden runs / giant audit turn) | `crates/goat2-host-ws/src/ws/replay.rs:363-594`, `replay_fold.rs:27-160` | Yes | **Fixed** — visible-turn counting, settled hidden latest-turn folding, kept-line/digest caps, `REPLAY_RULE = 5`. |
| Host desktop `read_page` all-unknown empty page cliff | `crates/goat2-host-ws/src/ws/replay.rs:45-66` | Yes | **Fixed** — `read_page_cursor` loop skips all-unknown pages transparently. |
| Host `replay_gap.rs`, `page_budget.rs`, `local_find_in_thread`, `project_pages*.rs`, `feeds_inbox.rs`, `storage_*`, `botWork` | `crates/goat2-host-ws/src/ws/` | No | **Safe** — bounded cursors, always admit >=1 line, explicit `truncated`/`remaining`/`Partial` signaling. |
| Host `goat2-host-core` (`preparation.rs:428`, `session.rs:290`, `dedupe.rs:288`) | `crates/goat2-host-core/src/core/` | Low | **Excluded (Read-Only Handoff)** — `+0L` in `goat2-host-core/src`; minor 64-line refusal / unknown-page scan notes logged for follow-up. |
| Web all timelines scroll-up bare-page freeze | `apps/web/src/components/chat/timelineEarlierHistory.ts:88-135`, `useEarlierHistoryPrefetch.ts:63` | Yes | **Fixed** — re-arms on `progressKey` (`oldestSeq:hasOlder:inheritedCursor`) change. |
| Web `MessagesTimeline` `openingFirstEntryId` blank deadlock | `apps/web/src/components/chat/MessagesTimeline.tsx:743-745` | Yes | **Fixed** — releases `openingFirstEntryId` when `!findListReady && openingStart > 0 && filteredRows.length === 0`. |
| Web Bot Chat blank void on open & bare scroll-up | `apps/web/src/bot-home/useBotHistoryBridge.tsx`, `apps/web/src/app/BotChat.tsx` | Yes | **Fixed** — escalating auto-bridge (`100->200->400->500`, 12 pages/burst) + `BotBareHistoryFallback`. |
| Web Side Chat empty state hiding older history | `apps/web/src/threads/thread-mode/ThreadColumn.tsx:852` | Yes | **Fixed** — added `&& !thread.hasOlder`. |
| Web `Cmd+F` bare-page & forked inherited-page freeze | `apps/web/src/components/chat/useThreadFindNavigation.ts:276`, `apps/web/src/timeline/ThreadFind.tsx:162,192` | Yes | **Fixed** — keyed on `progressKey` and `inheritedCursorKey`. |
| Web `#7221` open-request-on-older-page stalls (Dock & Inbox) | `apps/web/src/requests/useDock.tsx:134-146`, `apps/web/src/inbox/InboxDecisionDetail.tsx:85-108` | Yes | **Fixed** — gated on live connection & `!pageReqId && !pageError`, keyed on `(oldestSeq, inheritedCursor)`, `limit = 250`. |
| Web `BotChatExportDialog` (`botChatHistory.ts`), `olderLinesReader.ts`, `artifactWindow.ts`, `mediaLibrary.ts`, `boardState.ts` | `apps/web/src/`, `packages/goat2-client/src/` | No | **Safe** — unbounded raw paging or cursor-paginated feeds (all-unknown cliff resolved by Host `local_page` fix). |
| Web `AgentTranscript.tsx:249` / `WorkerPanel.tsx:267` / `useSentCallReveal.ts:99` | `apps/web/src/agents/`, `bot-home/`, `components/chat/` | Low-Med | **Follow-up noted** — deferred to keep PR focused and avoid unrelated panel UI churn. |
| iOS Bot Chat false empty state, hidden header, `maxPagesWithoutRows = 12`, Find 1-page, `hasNoLines` truncation | `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBot*.swift` | Yes | **Fixed** — auto-bridge on open, `maxPagesWithoutRows = 24`, `showsEmptyChat`/`showsOlder`/`wantsOlderHistory` guards, Find bar multi-page, `hasNoLines` stepping. |
| iOS Coding Threads / Subagents / Side-Chats / Forks blank placeholder trap | `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadFeedPlaceholderView.swift:22-39` | Yes | **Fixed** — guarded `loadedContent` and `hiddenContent` with `!detail.hasMoreHistory`. |
| iOS Thread scroll-up cap, Find bar, History Jump, Inbox 400-line cliff | `ThreadDetailViewModel+OlderHistory.swift`, `ThreadDetailView.swift:752`, `ThreadHistoryJump.swift:62`, `LiveGoatCoreClient+InboxRequests.swift:55-76` | Yes | **Fixed** — `maxPagesWithoutRows = 24`, Find `limit: 500`, escalating Jump & Inbox limits (`100->200->400->500`, Inbox 8 pages). |
| iOS Fleet / Archive / Artifacts / PRs / Issues / Routines / Decision History | `apps/mobile-ios/Sources/` | No | **Safe** — structured server cursors (`nextCursor`/`hasMore`). |
| Android shared older-page engine (`MAX_BARE_PAGES = 8`, fixed `100`, unfiltered return, false `Accepted` on restarts) | `apps/mobile-android/.../core/rpc/LiveThreadOlderPages.kt` | Yes | **Fixed** — escalating limit up to `500`, `MAX_BARE_PAGES = 24`, `hasVisibleItem` predicate, `Unavailable` on max restarts. |
| Android Bot Chat data layer (blank open on bare tail, false Offline error on bare `loadOlder`) | `apps/mobile-android/.../features/bots/LiveGoatBotThreadPages.kt` | Yes | **Fixed** — `isBotChatVisibleItem` + auto-bridge in `open()` + escalating `loadOlder()` without false Offline error. |
| Android Thread open (`PAYLOAD_TOO_LARGE` / `maxBytes`) & Inbox `MAX_OLDER_PAGES = 3` | `LiveThreadOpenLoader.kt:190-204`, `LiveInboxCards.kt:278` | Yes | **Fixed** — added `maxBytes = 512 KiB` + `10 -> 1` fallback; raised `MAX_OLDER_PAGES` to `8`. |
| Android Bot Chat UI/VM (`GoatBotChatScreen.kt:384`, `GoatBotChatChrome.kt:73`, `GoatBotOlderHistory.kt:19`, `GoatBotViewModelActions.kt:305`, `GoatBotOpenRequests.kt:83`) | `apps/mobile-android/.../features/bots/chat/` | Yes | **Excluded (Handoff)** — owned by sibling Android lane; mitigated on open/scroll by `LiveGoatBotThreadPages.kt` + `LiveThreadOlderPages.kt`, exact UI/VM handoff documented in PR body. |
| Android Thread UI/VM (`ThreadFeedList.kt:202`, `ThreadOlderHistoryLoading.kt:71-115`, `ThreadFeedController.kt`, `ThreadDetailScreen.kt`) | `apps/mobile-android/.../features/threads/detail/` | Yes | **Excluded (Handoff)** — owned by sibling Android lane; mitigated by `LiveThreadOlderPages.kt` 5× limit escalation, exact UI/VM handoff documented in PR body. |

## 5. Verification Proofs (RED -> GREEN & Gates)

- **Host Rust (`cargo test -p goat2-host-ws`)**:
  - RED: `bot_chat_fresh_replay_includes_visible_messages_behind_15_hidden_watchdog_and_tool_runs` failed (`got 101 lines starting at seq Some(237)`); `bot_chat_fresh_replay_folds_giant_settled_hidden_latest_turn_and_keeps_visible_message` failed (`got 653 lines`).
  - GREEN: `cargo fmt --check` PASS; `cargo clippy -p goat2-host-ws --lib --tests -- -D warnings` PASS (0 warnings); `fold_settled` + `replay_fold` 21/21 PASS; full `cargo test -p goat2-host-ws --lib` 838/839 PASS (1 unrelated pre-existing `ws_remote::remote_projects::tests::the_owner_answers_its_projects_with_its_secrets_redacted` sensitive workspace root check).
- **Web/Desktop**:
  - RED: `timelineEarlierHistory.test.ts` bare-page re-arm failed (`expected 2, got 1`); `botChatBarePages.test.tsx` open auto-bridge & fallback button both failed.
  - GREEN: `pnpm --filter @goat2/web typecheck` PASS; `pnpm check:parity` PASS (0 findings); `pnpm check:ratchets` PASS (0 regressions); Vitest 28/28 PASS (`timelineEarlierHistory`, `botChatBarePages`, `BotChat`, `rowsFilter`, `ThreadFind`, `useDock`).
- **Android**:
  - RED: `BotChatBarePagesHistoryTest` 2/2 failed before fix.
  - GREEN: `./gradlew :app:testPreviewDebugUnitTest --tests "si.goat.mobile.BotChatBarePagesHistoryTest" --tests "si.goat.mobile.Beta33BotHistoryTest"` 27/27 PASS.
- **iOS**:
  - RED: `BotChatBarePagesHistoryTests` 2/2 failed before fix.
  - GREEN: `swift test --package-path apps/mobile-ios --filter "BotChatBarePagesHistoryTests|Build31BotHistoryTests|Build31BotSyncTests|ThreadFeedPlaceholderTests|Build27FeedRescueTests"` 38/38 PASS; `Build26ScrollUpPaginationTests|Build20RichContentMediaDiffTests|ThreadHistoryJump` 37/37 PASS.
- **NOT RUN:** Live iOS Simulator / Android Emulator paired UI E2E (`scripts/mobile-paired-e2e.ts`) — not run in this isolated bundle delivery lane (all 4 layers verified via RED->GREEN unit/integration tests + desktop Light/Dark visual proof; coordinator will run native simulator/emulator evidence if required before PR merge).
