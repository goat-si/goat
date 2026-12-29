# MOB-2: Rust-First Mobile SSOT for Thread List V2 Partitioning, Launch Fold, and Bot Visibility

## Goal
Unify the duplicated iOS (~2,200L across `Thread*.swift`) and Android (~1,060L across `ThreadsBotVisibility.kt` and `ThreadsListV2Partition.kt` + helpers) Thread List V2 partitioning, launch-fold grouping, project-view block projection, Priority read plans, and GOAT Bot visibility logic into a single pure-Rust, deterministic, clock-free SSOT inside `crates/goat2-client-core/src/domains/thread_groups/` with synchronous, panic-contained UniFFI exports in `crates/goat2-client-ffi/src/thread_groups_ffi.rs` (PR 1; Swift/Kotlin deletion follows in PR 2).

## Baseline & Audit Evidence
- Baseline commit: `52ab93e2` (`origin/goat2`, rebased from `4bc33b8cce27ead7bef0936cb943c97cc210584e`, 2026-12-29).
- Read-only source audit (observed at `4bc33b8cce27ead7bef0936cb943c97cc210584e`):
  - iOS:
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadGoatBotVisibility.swift` (339L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListBotsFold.swift` (288L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartitionModels.swift` (199L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition.swift` (417L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition+LaunchFold.swift` (685L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition+Projects.swift` (221L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition+Order.swift` (39L)
    - `apps/mobile-ios/Sources/Features/Threads/List/ThreadListLaunchPages.swift` (303L)
    - `apps/mobile-ios/Sources/Features/Threads/HostScopedThreadID.swift` (109L)
  - Android:
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsBotVisibility.kt` (301L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsListV2Partition.kt` (762L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsListV2SearchAndPriority.kt` (439L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsListV2Models.kt` (350L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsProjectView.kt` (153L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsLaunchedGroups.kt` (132L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsLaunchPages.kt` (280L)
    - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/models/HostScopedThreadId.kt` (57L)
  - Canonical Web/TS reference:
    - `packages/goat2-client/runtime/goatBot/visibility.ts`
    - `packages/goat2-client/runtime/state/launchFold.ts`
    - `packages/goat2-client/runtime/state/threadListPriority.ts`
    - `packages/goat2-client/src/shared/threadSort.ts`
    - `apps/web/src/sidebar/sidebarPartitionCache.ts`
    - `apps/web/src/components/sidebar/projectScope.ts`
  - Existing Rust primitives reused (zero duplication):
    - `crates/goat2-client-core/src/domains/thread_groups/{thread_order,summary,rollups,list_fill}.rs`
    - `crates/goat2-client-core/src/domains/project_sections/mod.rs` (`project_sections`)
    - `crates/goat2-client-core/src/composer_subagent/{child_kind,nested_fold}.rs` (`classify_thread_child`, `fold_nested_thread_tree`, `LaunchLift`, `LaunchChildState`, `LaunchUnfoldedSummary`, `OrganizedParentMode`)
    - `crates/goat2-client-core/src/indexes/{shell,remote_id}.rs` (`card_is_priority`, `effective_priority_flags`, `decode_remote_machine_thread_id`, `js_trim`)
    - `crates/goat2-client-core/src/ingest/parser_cards.rs` (`normalize_thread_lookup_key`)

### iOS vs Android Parity Drift Table

| # | Area | iOS (`4bc33b8`) | Android (`4bc33b8`) | Canonical Rust SSOT Rule |
|---|---|---|---|---|
| 1 | `isGoatBotLaunch` with `remote-channel-worker:` | Checks both `channel-worker:` and `remote-channel-worker:` (`ThreadGoatBotVisibility.swift:59-64`). | Checks only `channel-worker:`, missing `remote-channel-worker:` (`ThreadsBotVisibility.kt:169-174`). | Include both `channel-worker:` and `remote-channel-worker:` in `is_channel_worker_thread_id` and `is_goat_bot_launch`. |
| 2 | `knownBotSession` raw vs scoped matching | Matches exact ID, raw ID, AND `format(machineID, raw)` (`ThreadGoatBotVisibility.swift:311-323`). | Matches exact ID or raw ID only; `knownBotSessionKeys` omits raw when `env` is present (`ThreadsBotVisibility.kt:44-57,79-80`). | Emit both raw and host-scoped keys in `known_bot_session_keys`, and check exact, raw, and scoped forms in `matches_known_bot_session`. |
| 3 | Folded bot closure & promotion boundary | Skips promoted threads in folded bot closure and intersects output with loaded IDs (`ThreadGoatBotVisibility.swift:178-207,280`). | `withAgentChildren` does not stop at `promotion` and `computeHiddenBotThreadIds` can return unloaded parent keys (`ThreadsBotVisibility.kt:129-143,108`). | Stop at `promotion` (`origin.kind == "promotion"` or `launched_by == "promotion"`) in both closures; intersect result with loaded thread IDs. |
| 4 | `isGoatBotOwnWork` / `isBotDispatchedWork` | Handles `botWorkKind == "general"`, worker prefixes, `chore`, `channel-child-work:`, and legacy `launchedBy` string (`ThreadGoatBotVisibility.swift:74-110`). | Omits legacy `launchedBy` fallback and has dead `worktreePath == null` branch (`ThreadsBotVisibility.kt:145-157`). | Canonical `is_goat_bot_own_work` + `is_bot_dispatched_work` covering all prefixes, `chore`, `channel-child-work:`, non-empty `bot_work_kind`, and legacy `launched_by`, stopping on `promotion`. |
| 5 | Running bot coding fold: side chats, pinned bots, hold order | Excludes side chats; does not exclude pinned running bots when `showBotThreads` is on (`ThreadGoatBotVisibility.swift:115-151`). | Omits side-chat exclusion; keeps pinned non-snoozed running bots in Pinned when `showGoatBotThreads` is on; sorts running before held (`ThreadsBotVisibility.kt:226-237`, `ThreadsListV2Partition.kt:67-71`). | Exclude archived, side chats, and promoted; keep pinned non-snoozed bot coding threads in Pinned when `show_bot_threads` is true; sort running before held, then newest timestamp DESC, then canonical scope key ASC. |
| 6 | Dispatching-bot resolution | BFS over `launchOrigin`, `parentThreadID`, `lineageParentThreadID` (32 hops) matching `activeThreadID`, fallback to `bot-main`/`goat`/first; misses direct `botId` (`ThreadListBotsFold.swift:35-77`). | Checks direct `botId` first, walks single parent pointer, returns `null` (label falls back to `isMain`/`"GOAT"`) (`ThreadsBotVisibility.kt:247-284`). | Check direct `bot_id` first, then `active_thread_id` match across full 3-link BFS (max 32 hops), returning both `exact_bot_id` and main-bot fallback (`is_main`, `"bot-main"`, `"goat"`, or first / `"GOAT"`). |
| 7 | Priority rank: `FAILED` & `childCounts.needsYou` | Rank 0 checks `childCounts.needsYou > 0`; does not rank bare `failed` as rank 2 (`ThreadListPartition.swift:19-45`). | Ranks `failed && !settled` as rank 2; omits `childCounts.needsYou > 0` (`ThreadsListV2SearchAndPriority.kt:197-210`). | Canonical `threadListPriority.ts:144-160`: rank 0 includes `host_children_needs_you > 0`; bare `failed` is not rank 2 unless unread/woke. |
| 8 | Priority holds & releases | Supports `priorityHolds` only (`ThreadListPartition.swift:39-44`). | Supports both `priorityHolds` and `priorityReleases` (`ThreadsListV2Partition.kt:279-286`). | Support both `priority_holds` and `priority_releases` (canonical `holdThreadPriorityRank`). |
| 9 | Pinned & Active section ordering | Keyless pins preserve input order; Active preserves input order (`ThreadListPartition.swift:404-416`). | Keyless pins sort by `createdAt` DESC; Active sorts by `activeOrderKey` + `max(promptMs, unsettledMs)` DESC (`ThreadsListV2Partition.kt:305-312`). | Canonical `threadSort.ts`: `sort_pinned_threads` (keyed ASC, keyless `created_at_ms` DESC) and `sort_active_threads` (implied `"0..."` anchor key ahead of arranged keys). |
| 10 | Launch fold cycle removal, cross-machine join, & unfolded tracking | Full cycle removal (all loop nodes stay roots), cross-machine descendant BFS join, split `unfoldedAll` vs `unfoldedEscaped` (`ThreadListPartition+LaunchFold.swift:204-470`). | DSU drops only closing edge (keeps partial cycle folded), no cross-machine descendant join, single `unfoldedCount` (`ThreadsListV2Partition.kt:120-258`). | Reuse `composer_subagent::fold_nested_thread_tree` (full cycle removal + iterative bottom-up `stays_folded_under_launcher` + split `unfolded_by_parent` / `unfolded_escaped_by_parent`) plus `join_foldable_descendants`. |
| 11 | Launch fold sibling sort key | Sorts by `(stateRank, updatedAt DESC, offset)` (`ThreadListPartition+LaunchFold.swift:426-435`). | Sorts by `(stateRank, promptTimestampMs DESC, scopeKey ASC)` (`ThreadsListV2Partition.kt:247-255`). | Canonical `launchFold.ts:288`: `(state_rank ASC, prompt_sort_timestamp_ms DESC, canonical_scope_key ASC, input_index ASC)`. |
| 12 | Project filter cross-project active work & disjoint scope | Keeps active work from other projects listed while browsing (`ThreadListPartition.swift:92-104`). | Strict project filter + `isDisjointScope` returns strictly empty (R5-07) (`ThreadsListV2Partition.kt:79-88`). | Explicit `is_disjoint_scope` guard (returns empty) + `keep_cross_project_active_work` (default `true` for web `projectScope.ts` parity). |
| 13 | Selected / on-screen root visibility across closed shelves | Selected folded child's outermost root stays visible across `Working`, `Settled`, and `Snoozed` shelves and past `pageLimit` (`ThreadListPartition.swift:244-267`). | `onScreen` keeps rows visible on closed `Settled` only, not `Working` or `Snoozed`; omits non-settlement `hiddenIdle` window (`ThreadsListV2Partition.kt:318-323,458-490`). | Resolve outermost root for `selected_thread_id` and `on_screen_thread_ids`; keep visible across all closed shelves and past `page_limit`; compute both `hidden_settled_count` and legacy `hidden_idle_count`. |
| 14 | Host-scoped ID encoding | Supports `env::raw` only (`HostScopedThreadID.swift:6-109`). | Supports `env::raw`, `::$<len>:<env><raw>`, and `goat2-remote:<node>:<raw>` (`HostScopedThreadId.kt:1-57`, `ThreadsLaunchPages.kt:95-110`). | `thread_ref.rs` normalizes all three formats (wrapping `ingest::normalize_thread_lookup_key` + `indexes::decode_remote_machine_thread_id` + UTF-16-safe `::$<len>:` parser). |
| 15 | Priority read plans (`Mark all read` / `Clear read`) | Exposes `foldedUnseenByParentID` and `unreadGroupsByRowID` (`ThreadListPartition.swift:387-395`). | Builds full `PriorityReadPlan` (`markReadIds`, `releaseKeys`, `rowKeyByThreadId`, `groupCounts`) (`ThreadsListV2SearchAndPriority.kt:287-357`). | Compute full `mark_all_read_plan` and `clear_read_plan` plus `folded_unseen_by_parent_id` in Rust. |
| 16 | Search mode ranking & idle row variant | Fuzzy score + unmatched host tail; shows idle unsettled threads as slim (`ThreadListPartition.swift:140-141`, `+LaunchFold.swift:640-683`). | 4-tier exact/prefix/substring/metadata + content-only message matches; shows idle unsettled threads as Card (`ThreadsListV2SearchAndPriority.kt:42-73`, `ThreadsListV2Partition.kt:519-564`). | Canonical 4-tier ranking + message-matched hits + unmatched host-page tail preserved; idle unsettled search hits render as Card (matching Android; snoozed/settled render Slim). |
| 17 | Folded child host counts in `own_lift` | Does not pass host `children` counts into folded-child `ownLift` (`ThreadListPartition+LaunchFold.swift:374-387`). | Does not pass host `children` counts into `ownLaunchLiftFor` (`ThreadsListV2SearchAndPriority.kt:206-221`). | Pass `host_child_running: 0, host_child_needs_you: 0` into `ThreadFoldNodeInput` so pinned/detached grandchildren cannot falsely lift a quiet parent; keep host counts for top-level Priority and launcher group summaries. |
| 18 | Working shelf order & collapsed Settled hidden count | Working preserves input order; collapsed Settled reports `hiddenSettledCount = 0` (`ThreadListPartition.swift:257-363`). | Working sorts by `updatedEpochMs DESC`; collapsed Settled reports `(settled.size - settledLimit).coerceAtLeast(0)` (`ThreadsListV2Partition.kt:312-323`). | Working preserves input order (iOS parity); collapsed Settled reports `settled.len().saturating_sub(page_limit)` (Android parity for Show more counts). |
| 19 | External job thread opening & promoted child links | Opening a job thread from its job sheet never creates a list row; only pre-existing list rows stay; clears `parentByChildID` for promoted children (`ExternalJobPlaces.swift:58-61`, `ThreadsViewModel+Launched.swift:24-33`). | `openRows` vs `onScreen` split keeps only pre-existing list rows (`ThreadsLaunchedGroups.kt:26-34`). | Explicit `kept_job_row_ids` input (distinct from `on_screen_thread_ids`); `without_job_threads` runs before on-screen root resolution and clears `parent_by_child_id` for promoted children. |

## Decisions
- **Reuse over reimplementation:** Delegated settled/project thread ordering to `thread_groups::order_threads`, group summary/counts to `thread_groups::GroupCounts`, project bucketing to `project_sections::project_sections`, child classification & nested fold/lifts/unfolded counts to `composer_subagent::{classify_thread_child, fold_nested_thread_tree}`, priority flag checks to `indexes::{card_is_priority, effective_priority_flags}`, and remote/scoped ID normalization to `indexes::decode_remote_machine_thread_id` + `ingest::normalize_thread_lookup_key`.
- **Zero-conflict file layout:** Kept all edits strictly within `crates/goat2-client-core/src/domains/thread_groups/`, `crates/goat2-client-core/tests/`, `crates/goat2-client-ffi/src/thread_groups_ffi.rs` + `crates/goat2-client-ffi/src/thread_groups_ffi/`, and this devlog. Did not touch `lib.rs`, `domains/mod.rs`, `Cargo.toml`, `crates/goat2-host-core/src/*`, `apps/mobile-ios/*`, `apps/mobile-android/*`, or `scripts/*`.
- **Module sizing:** Split core and FFI logic into focused submodules (largest production `.rs` file is `partition.rs` at 730L, well below the 1,000L cap).
- **FFI panic containment:** Every new UniFFI export in `crates/goat2-client-ffi/src/thread_groups_ffi/` wraps execution in `std::panic::catch_unwind(AssertUnwindSafe(...))` with deterministic fallbacks (`FfiThreadListLayout::panic_recovered` distinguishes a contained panic from a legitimately empty account).
- **C4 Cross-Model Review (codex / Claude Opus 5.6 high):**
  - Round 1 on `3e2f60ba742b259ce1857b439ae3b0f482bb40fb` -> `REQUEST_CHANGES` (0 P0, 4 P1, 5 P2, 3 P3). All 4 P1 + 5 P2 + 3 P3 resolved with regression tests in `9e22f4cc9d1bc82f7f2119e6c4a33876cf1d8370`.
  - Round 2 on `9e22f4cc9d1bc82f7f2119e6c4a33876cf1d8370` -> `APPROVE` (0 P0, 0 P1, 2 P2, 2 P3). Both remaining P2s (order `without_job_threads` before cross-machine joined-descendant filtering; use raw classification for unlisted hidden subagent bridges) and P3 (`repo:` identity normalization) resolved with regression tests in `f274ce0bacca21931f685a89c9934b187821f89a`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/client-core-thread-list-partition-ssot` | MOB-2 lane | Rust-First Mobile SSOT for Thread List V2 Partitioning, Launch Fold, and Bot Visibility + UniFFI exports | Code tip `f274ce0bacca21931f685a89c9934b187821f89a` (2026-12-29) |

## Verification Proofs
All observed fresh on code tip `f274ce0bacca21931f685a89c9934b187821f89a` (base `origin/goat2` `52ab93e2`):
- `cargo fmt --all -- --check` -> PASS (0 diffs).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-client-core -p goat2-client-ffi -- -D warnings` -> PASS (0 warnings).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=1 cargo test --locked -p goat2-client-core -p goat2-client-ffi` -> PASS (958 core unit tests incl. 67 `domains::thread_groups` tests + all core integration tests incl. `thread_list_partition_golden` + 421 FFI lib tests + all FFI integration tests, 0 failures; single-threaded used to avoid host SQLite scheduler contention seen in unrelated lifecycle tests at 4 threads).
- `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 without a layer, 0 layer violations).
- `pnpm check:ratchets` -> PASS (all ratchets green, 0 new files > 1,000L, 0 production `unwrap()`/`expect()`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `git diff --stat origin/goat2..HEAD -- crates/goat2-host-core/src` -> `0` lines.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> run on final commit including this devlog.
- `NOT RUN:` Full workspace `cargo test --workspace`, iOS Swift build/tests, Android Kotlin build/tests (out of scope for PR 1 pure Rust SSOT; Swift/Kotlin migration follows in PR 2).

## Open Gaps
- PR 2 (separate follow-up lane): replace Swift (`apps/mobile-ios/Sources/Features/Threads/List/Thread*.swift`) and Kotlin (`apps/mobile-android/.../ThreadsBotVisibility.kt`, `ThreadsListV2Partition.kt`, etc.) implementations with thin adapters calling the new UniFFI exports after Swift/Kotlin bindings regeneration.
