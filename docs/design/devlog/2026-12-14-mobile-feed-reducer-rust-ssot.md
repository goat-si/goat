# Mobile Feed Reducer Rust SSOT & Zero-JSON RowBatch Bridge (Stage 2)

## Goal

Consolidate the 4x duplicated mobile feed row reducer (`reducer.ts`, `FeedModel.swift`, `FeedModel.kt`, and test-only `tests/support/feed_reducer.rs`) into a single Rust Source of Truth in `crates/goat2-client-core`, expose it through a synchronous, typed UniFFI facade in `crates/goat2-client-ffi/src/row_batch_ffi.rs`, turn Swift (`FeedModel.swift`) and Kotlin (`FeedModel.kt`) into dumb views that purely apply Rust-projected `RowBatch` deltas and forward user gestures, and eliminate `JSON.stringify(batch)` on the hot structural path in `GoatThreadFeedView.tsx` (serving both `ThreadFeedNativeAdapter.tsx` and `GoatBotNativeFeed.tsx`).

Rollout invariants:
- Preserve all `#6011` and `#6015` rich-card RN fallbacks, test harnesses, and retired Part 12 Labs graduation (do NOT restore any Labs UI or flags).
- Zero overlap with Markdown/CJK parser (`crates/goat2-client-markdown`, `FeedMarkdown.swift`, `FeedMarkdown.kt`), `zstd_bridge.rs`, `pen/`, `apps/web`, or `apps/desktop`.
- `merge=false`, `0 ci:*` labels, NO `ui-screenshot-waived`; hand off exact `headSha` for Release Hermes iOS Simulator verification (`thr_9e715430`).

## Classification & Gates

- **Work Class:** **C4** (crosses Rust core, UniFFI public contract, Swift/Kotlin native modules, and JS/JSI bridge).
- **Gate D-1 (Phase A — Design Audit BEFORE coding):** Independent `codex / gpt-6.3-astra` (`reasoningEffort: high`, `serviceTier: default`, `role: "review"`) must return `PASS` (0 P0/P1) on this design before Phase B begins.
  - Round 1 (`thr_c8946ba36c23a67881be2aa4ad072923`): `BLOCK` (0 P0, 10 P1, 4 P2).
  - Round 2 (`thr_c8946ba36c23a67881be2aa4ad072923`): `BLOCK` (0 P0, 5 P1, 4 P2).
  - Round 3 (`thr_c8946ba36c23a67881be2aa4ad072923`): `BLOCK` (0 P0, 1 P1: `Option<&[RowOp]>` cannot represent `VecDeque<(u64, RowOp)>` or tail-only split of `Insert`/`ResetWindow`). Resolved in Revision 4 below via shared non-mutating `DrainPlan`.
- **Phase C (Dual Independent Code Audits, separate threads from Design Auditor):**
  1. Fresh `codex / gpt-6.3-astra` (`high`/`default`, `role: "review"`) — `PASS` (0 P0/P1).
  2. Fresh `codex / xai/grok-4.7` (`role: "review"`) on exact final HEAD — `PASS` (0 P0/P1).

## Baseline & Audit Evidence

Baseline commit: `f9f9aaaad9` (`origin/goat2`, 2026-12-14).

Observed duplication and hot-path bottlenecks (verified against `f9f9aaaad9`):
1. **4x duplicated feed reducer + row validator + diff computation:**
   - `apps/mobile/modules/goat-thread-feed/src/reducer.ts` (407 lines): TS reference reducer, `ROW_SCHEMA`, `isHttpUrl`, `validateRow`, `applyRowBatch`, `summarizeRows`.
   - `apps/mobile/modules/goat-thread-feed/ios/FeedModel.swift` (460 lines): Swift copy of `JSONValue`, `schemas`, `feedIsHttpUrl`, `feedValidateRow`, `LinkedRows`, `FeedModel.apply`, `FeedDiff`.
   - `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/FeedModel.kt` (493 lines): Kotlin copy of `SCHEMAS`, `feedIsHttpUrl`, `feedValidateRow`, `LinkedRows`, `FeedModel.apply`, `FeedDiff` (previously hit O(ops x rows) bugs fixed in `#5961`).
   - `crates/goat2-client-core/tests/support/feed_reducer.rs` (586 lines): Rust test-only JSON copy of `reducer.ts`, not wired into production `crates/goat2-client-core/src/`.
2. **Schema drift in `crates/goat2-client-core/src/projection/row.rs`:**
   - `RowBody::User` (`row.rs:227-230`) and `RowBody::Assistant` (`row.rs:231-234`) omit `meta: Option<String>` and `actions: Option<Vec<MessageAction>>` required by `contract.ts:84-107`, `reducer.ts:51-55`, `FeedCells.swift:284-314`, `FeedHolders.kt:339`, and `row-batches.json:2066-2208`.
   - `RowBody::HtmlRender.height` and `RowBody::McpApp.height` (`row.rs:300,310`) use `u32`, while `contract.ts` / `reducer.ts:130-131` accept any positive finite IEEE-754 number (`0.5`, `4294967296`, etc.).
   - `FeedRow::validate` (`row.rs:418-423`) rejected `base + utf16_len > MAX_SAFE_INTEGER`, while `reducer.ts:183-185,310-323` validates `lane.base <= MAX_SAFE_INTEGER` independently.
3. **Hot-path JSON serialization bridge:**
   - `apps/mobile/modules/goat-thread-feed/src/GoatThreadFeedView.tsx:99` serializes every batch via `view.applyRowBatch(JSON.stringify(batch))`.
   - `GoatThreadFeedModule.swift:66` + `GoatThreadFeedView.swift:154-159` and `GoatThreadFeedModule.kt:54` + `GoatThreadFeedView.kt:227-237` re-parse that JSON off-main before running duplicated native reducers.
4. **Linking, WebView & Startup Constraints:**
   - `apps/mobile/plugins/withGoatPenRs.cjs` excludes `goat-pen-rs` when `GOAT_MOBILE_LINK_PEN_RS=0` or Rust artifacts are absent. Expo autolinking resolves `@goat/mobile-thread-feed-native` to Gradle project `:goat-mobile-thread-feed-native`.
   - `apps/mobile/modules/goat-pen-rs/linking.test.ts:168` forbids running Rust code at Expo module creation.
   - `ios/FeedWebViewPool.swift:117-124` and `android/.../FeedWebViewPool.kt:147-155` depend on `feedIsHttpUrl` independently of the reducer.
   - `crates/goat2-client-core/Cargo.toml` is Layer 0 pure Rust (`serde`/`serde_json` are `dev-dependencies` only).

## Architecture & Design Specification (Revision 4 — Post Gate D-1 R3)

### 1. Layer 1 — Rust SSOT (`crates/goat2-client-core/src/projection/`)

#### 1.1 Exact Schema & Numeric Contract Parity (`row.rs`, `json.rs`, `queue.rs`, `projector.rs`, `cursor.rs`)
- Add `MessageAction`:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct MessageAction {
      pub id: String,
      pub label: String,
      pub symbol: Option<String>,
  }
  ```
- Extend `RowBody::User` and `RowBody::Assistant` with `meta: Option<String>` and `actions: Option<Vec<MessageAction>>` (updating `projector.rs:1539-1542`, `json.rs`, `queue.rs` byte accounting for `meta` + `actions`, and all existing Rust test constructors).
- Validate `actions`: every `MessageAction` must have `!action.id.is_empty()` (`InvalidRowReason::EmptyActionId`).
- **Fractional & large finite `height: f64` (fixes R1 P1-1 & R2 P1-2):**
  - Change `RowBody::HtmlRender.height` and `RowBody::McpApp.height` from `u32` to `f64` (retaining `PartialEq`, dropping `Eq` on `RowBody`, `FeedRow`, `RowOp`, `RowBatch`, `EntryRow`, `FeedEntry`, AND internal `Listed` in `projector.rs:229-231`!).
  - Validate `height.is_finite() && height > 0.0` (else `InvalidRowReason::ZeroHeight`).
  - In `json.rs`, serialize integer-valued finite heights in `0..=MAX_SAFE_INTEGER` without trailing `.0` (e.g. `240`) and fractional/larger finite heights with full `f64` representation (e.g. `0.5`, `4294967296`).
- **Dual-Boundary Safe-Integer & Checked-Arithmetic Policy (fixes R1 P1-1, R1 P1-5, & R2 P1-2):**
  - `MAX_SAFE_INTEGER = (1u64 << 53) - 1` (`9_007_199_254_740_991`).
  - **Projector-safe validation (`FeedRow::validate()`):** Preserved unchanged on lane ends (`base.checked_add(utf16_len(&value)) <= MAX_SAFE_INTEGER`), keeping `crates/goat2-client-core/tests/projection_projector.rs:1199-1215` 100% intact so `RowProjector` never accepts a lane whose subsequent `AppendText.offset` would exceed `MAX_SAFE_INTEGER`!
  - **Permissive feed-ingress validation (`FeedRow::validate_for_ingress()`, used by `FeedReducer`):** Matches `reducer.ts:183-185,310-323` exactly — validates `lane.base <= MAX_SAFE_INTEGER` and `lane.base.checked_add(utf16_len(&lane.value)).is_some()` (accepting a non-empty lane starting at `MAX_SAFE_INTEGER` on `Insert`/`ResetWindow`/`ReplaceText`/`UpdateItem` without overflow).
  - On `AppendText`: `offset <= MAX_SAFE_INTEGER`, `base <= MAX_SAFE_INTEGER`, `held_base.checked_add(held_units) == Some(offset)` (else `OffsetMismatch`, zero overflow even if `held_base == MAX_SAFE_INTEGER`), `base >= held_base` (else `Invalid`), `drop = base - held_base`, `joined_units = held_units.checked_add(text_units)` (overflow -> `Invalid`), `drop <= joined_units` (else `Invalid`), and `byte_at_unit(&joined, drop)` refuses mid-surrogate-pair cuts (`Invalid`).
  - Fix unchecked `u64` arithmetic in `crates/goat2-client-core/src/cursor.rs:71-77,91-93,106-123` (`checked_add` / `saturating_add` in `Utf16Text::end()` / `push_str` / `locate_in_buf`) and `crates/goat2-client-core/src/projection/projector.rs:1322,1348-1352` (`checked_add` returning `ProjectionError::TextMismatch` on `u64` overflow instead of panicking on untrusted `ChangeBatch` offsets).
  - **Android `Long` numeric propagation (fixes R2 P1-2):** Upgrade `FeedModel.kt` (`revision: Long`, `TextLane.base: Long`, `FeedBatchOutcome.Applied(revision: Long, ...)`, `Rejected(revision: Long, ...)`), `FeedJson.kt` (`count: Long?` accepting `0L..=9_007_199_254_740_991L`), and `FeedHolders.kt:429-430` (`additions`/`deletions` as `Long`) so safe integers above `Int.MAX_VALUE` never truncate or fail on Android.

#### 1.2 Incremental Streaming Deltas & Complete Native View Commands (`row.rs`)
- Add core reducer types to `row.rs`:
  - `RowBatchRejection`: `RevisionGap`, `OffsetMismatch`, `UnknownId`, `DuplicateId`, `Invalid` (`as_wire()`).
  - `RowBatchDiff`: `reset: bool`, `inserted: Vec<String>`, `removed: Vec<String>`, `reloaded: Vec<String>`, `updated: Vec<String>`, `text: Vec<String>`.
  - `RowPosition { id: String, position: u32 }`
  - `TextLaneUpdate { id: String, lane: TextLaneName, position: u32 }`
  - **Incremental `TextLaneDelta` (fixes R1 P2-1 & R2 P2-1 — O(chunk_len) FFI payload transfer, zero UTF-16 slicing in Swift/Kotlin):**
    ```rust
    pub enum TextLaneDelta {
        /// Pure suffix append (`drop == 0`): O(chunk_len) bytes across UniFFI (avoids quadratic cross-FFI copying
        /// of accumulated text). Swift appends in amortized O(chunk_len); Kotlin updates the single active row's
        /// string (O(1) in row count, zero copies of untouched rows).
        Append { id: String, lane: TextLaneName, position: u32, text: String, base: u64 },
        /// Full replacement (used on `replaceText` or front-trimmed `appendText` where `drop > 0`):
        /// Rust already computed the exact post-trim UTF-8 string, so native views do zero UTF-16 slicing.
        Replace { id: String, lane: TextLaneName, position: u32, base: u64, value: String },
    }
    ```
  - **Complete `FeedViewCommands` including Rust-computed overlapping-reset edit script (fixes P1-10):**
    - `reset: bool`
    - `structural: bool`
    - `reset_forgotten_ids: Vec<String>` (old IDs removed OR whose `FeedRowKind` changed during reset — native views call `forget(id)` on each)
    - `reset_kind_changed_ids: Vec<String>` (kept IDs whose kind changed during reset — iOS calls `reloadItems`, Android already forgets their `stableId` via `reset_forgotten_ids`)
    - `reset_kept_same_kind_count: u32` (when `0`, Android executes O(1) disjoint range remove + range insert)
    - `reset_removed_positions_desc: Vec<u32>` (when `reset && reset_kept_same_kind_count > 0`: old positions NOT in the surviving same-kind Longest Increasing Subsequence, strictly descending — Android executes contiguous range removals with **ZERO `DiffUtil`**!)
    - `reset_inserted_positions_asc: Vec<RowPosition>` (when `reset && reset_kept_same_kind_count > 0`: new positions NOT in the LIS, strictly ascending — Android executes contiguous range insertions!)
    - `reset_rebound_positions_asc: Vec<u32>` (when `reset && reset_kept_same_kind_count > 0`: new positions of surviving LIS rows, strictly ascending — Android executes contiguous `notifyItemRangeChanged` runs!)
    - `removed_positions_desc: Vec<u32>` (non-reset structural: old positions of `removed ∪ reloaded`, strictly descending)
    - `inserted_positions_asc: Vec<RowPosition>` (non-reset structural: new positions of `inserted ∪ reloaded`, strictly ascending)
    - `updated_positions: Vec<RowPosition>` (ascending new positions of `updated` rows)
    - `text_updates: Vec<TextLaneUpdate>` (ascending new positions + lane order `Text < Output` of `text`-only updates)
    - `prepended: bool` (true when structural/reset batch shifted previous first row to position > 0)
    - `changes_content_size: bool`
  - `FeedAppliedBatch`:
    - `from_revision: u64` (enables view-side expected-revision check before commit — fixes P1-6!)
    - `revision: u64`
    - `diff: RowBatchDiff`
    - `commands: FeedViewCommands`
    - `reset_rows: Vec<FeedRow>` (populated ONLY when `diff.reset == true`)
    - `ordered_ids: Vec<String>` (populated ONLY when `!diff.reset && commands.structural`)
    - `changed_rows: Vec<FeedRow>` (populated ONLY when `!diff.reset`: full rows for `inserted ∪ reloaded ∪ updated`)
    - `text_deltas: Vec<TextLaneDelta>` (populated ONLY for `commands.text_updates`: O(chunk_len) for streaming appends!)
  - `FeedApplyOutcome`:
    - `Applied { batch: FeedAppliedBatch }`
    - `Rejected { revision: u64, reason: RowBatchRejection, op_index: i32 }`

#### 1.3 Production O(N) `FeedReducer` (`crates/goat2-client-core/src/projection/reducer.rs`)
- Pure Rust, zero new dependencies (Layer 0).
- Stores `revision: u64`, `rows: Vec<HeldRow>` (`row: FeedRow`, cached `text_units: u64`, `output_units: u64`), `positions: HashMap<String, usize>`.
- **First-error ordering & wire-malformed op handling (fixes P1-2):**
  - `RowBatchInput { header_valid: bool, from_revision: u64, revision: u64, has_more: bool, ops: Vec<RowOpInput> }` where `RowOpInput` is `Valid(RowOp)` or `Invalid` (placed at its exact original op index!).
  - Exact evaluation precedence matching `reducer.ts:238-242,251-370`:
    1. If `!header_valid || from_revision > MAX_SAFE_INTEGER || revision > MAX_SAFE_INTEGER` -> `Rejected { revision: self.revision, reason: Invalid, op_index: -1 }`.
    2. If `from_revision != self.revision` -> `Rejected { revision: self.revision, reason: RevisionGap, op_index: -1 }`.
    3. If `revision <= from_revision` -> `Rejected { revision: self.revision, reason: Invalid, op_index: -1 }`.
    4. Iterate `(index, op)` sequentially `0..ops.len()`: if `op` is `RowOpInput::Invalid`, reject `Invalid` at `index`; otherwise validate/apply `op` transactionally. Thus `remove(["absent"])` at index 0 followed by malformed `meta: 7` at index 1 deterministically returns `UnknownId` at `op_index: 0`!
- **Algorithmic complexity & atomic rollback:**
  - Non-structural batches (`AppendText`, `ReplaceText`, `UpdateItem`): O(touched) overlay map (`HashMap<usize, HeldRow>`) + per-lane delta tracker (`LaneTouch`: tracks whether all touches in this batch were pure suffix appends with `drop == 0`, collapsing multiple `appendText` ops in one batch into a single `TextLaneDelta::Append`, or emitting `TextLaneDelta::Replace` if any `replaceText` or `drop > 0` occurred). Zero full-window clone; O(1) rollback on rejection.
  - Structural batches (`Insert`, `Remove`): lazy index-arena doubly-linked list built on first non-empty `Insert`/`Remove` (empty `Insert` still validates `after_id`; empty `Insert`/`Remove` do not flip `structural = true`). O(rows + ops) total.
  - `ResetWindow`: validates all incoming rows + duplicate check, discards arena & clears prior diff sets, installs new window, sets `reset = true`; subsequent ops in the same batch mutate the new window while preserving `diff.reset == true`. On commit, computes surviving same-kind LIS in O(N log N) to emit `reset_removed_positions_desc`, `reset_inserted_positions_asc`, and `reset_rebound_positions_asc` so Android `GoatThreadFeedView.kt` drops `DiffUtil` completely!
- Replace test-only reducer in `crates/goat2-client-core/tests/support/feed_reducer.rs` with a thin JSON adapter delegating all reduction & validation to production `goat2_client_core::projection::FeedReducer`.

### 2. Layer 2 — Typed Synchronous UniFFI Facade (`crates/goat2-client-ffi/src/row_batch_ffi.rs`)

- **Minimal `crates/goat2-client-ffi/src/lib.rs` diff:** Only `mod row_batch_ffi;` and `pub use row_batch_ffi::{...};` plus `pub(crate)` internal lock helpers on `indexes.rs` (`CardIndexes::with_core`) and `engine.rs` (`ClientCoreEngine::with_core_ref`) for `RowProjectorHandle`.
- **Zero async UniFFI exports:** 100% synchronous (`tests/bindgen.rs` asserts `!swift.contains(" async ")`, `!kotlin.contains("suspend fun")`, `!kotlin.contains("Reference.reachabilityFence(")`).
- **Collision-free FFI record/enum names (fixes P1-10):**
  - Export all `row_batch_ffi.rs` value types with explicit `Ffi*` names (`FfiFeedRowKind`, `FfiTextLaneName`, `FfiTextLane`, `FfiWorkStatus`, `FfiStatusTone`, `FfiPlanItemState`, `FfiMediaItemKind`, `FfiApprovalDecision`, `FfiMessageAction`, `FfiPlanItem`, `FfiMediaItem`, `FfiRowBody`, `FfiFeedRow`, `FfiRowOp`, `FfiRowBatch`, `FfiRowBatchInput`, `FfiRowBatchDiff`, `FfiRowBatchRejection`, `FfiRowPosition`, `FfiTextLaneUpdate`, `FfiTextLaneDelta`, `FfiFeedViewCommands`, `FfiFeedAppliedBatch`, `FfiFeedApplyOutcome`, `FfiProjectorOptions`, `FfiLiveBinding`, `FfiEntryRow`, `FfiFeedEntry`, `FfiFollowTitle`, `FfiOpCounts`, `FfiProjectorStats`) with exhaustive compile-time `From` conversions to/from `goat2_client_core::projection` types.
  - This guarantees ZERO Swift/Kotlin symbol collision between `GoatClientCore` (`FfiFeedRow`, `FfiTextLane`) and `GoatThreadFeedNative` (`FeedRow`, `TextLane`), both in CocoaPods/Gradle AND in single-module smoke compilations (`generate-bindings.sh --check`, `build-goat-pen-rs.sh check-host`).
- **Aggregate Payload & Collection Bounds (fixes P1-5):**
  - `MAX_ROW_BATCH_OPS = 65_536`
  - `MAX_ROW_BATCH_ROWS = 65_536`
  - `MAX_ROW_BATCH_BYTES = 32 * 1024 * 1024` (32 MiB aggregate across raw JSON UTF-8, row text/output/fields/scripts/documents, remove IDs, nested collections, and projector entry inputs)
  - `MAX_REMOVE_IDS_PER_OP = 65_536`
  - `MAX_NESTED_ITEMS_PER_ROW = 4_096` (per-row `actions`, `plan.items`, `media.items`, `decisions`, `labels`, `frame_domains`)
  - Raw JSON length is checked BEFORE `serde_json::from_str`; structured FFI inputs are walked for aggregate byte/item budget BEFORE acquiring state locks or mutating state! Exceeding bounds returns `ClientCoreError::BatchTooLarge` / `RowProjectorError::BatchTooLarge` without mutating state.
- **Two Thread-Safe UniFFI Objects + Strict Global Lock Order (fixes P1-3 & P1-4):**
  - **Global Acyclic Lock Hierarchy (strictly enforced across `goat2-client-ffi`):**
    `RowProjectorHandle.inner` (1) → `FeedReducerHandle.inner` (2) → `CardIndexes.inner` (3) → `ClientCoreEngine.state` (4)
    - No Level `k` lock is EVER acquired while holding any lock `>= k`. Zero callbacks run while any lock is held.
  1. **`FeedReducerHandle`** (Level 2 lock only, panic/poison -> `ClientCoreError::Poisoned`):
     - `new() -> Arc<Self>`
     - `revision() -> Result<u64, ClientCoreError>`
     - `row_count() -> Result<u32, ClientCoreError>`
     - `rows() -> Result<Vec<FfiFeedRow>, ClientCoreError>`
     - `row_by_id(id: String) -> Result<Option<FfiFeedRow>, ClientCoreError>`
     - `row_at(index: u32) -> Result<Option<FfiFeedRow>, ClientCoreError>`
     - `position_of(id: String) -> Result<Option<u32>, ClientCoreError>`
     - `apply_batch(batch: FfiRowBatch) -> Result<FfiFeedApplyOutcome, ClientCoreError>`
     - `apply_batch_input(input: FfiRowBatchInput) -> Result<FfiFeedApplyOutcome, ClientCoreError>` (preserves exact first-error ordering for structured JSI batches!)
     - `apply_batch_json(json_utf8: String) -> Result<FfiFeedApplyOutcome, ClientCoreError>` (bounded JSON ingress for fixture tests & old-JS OTA compatibility)
     - `reset() -> Result<(), ClientCoreError>`
  2. **`RowProjectorHandle`** (Level 1 lock; exposes full lifecycle & recovery — fixes P1-3 & P1-4):
     - `new(scope: StreamScope, options: FfiProjectorOptions) -> Arc<Self>`
     - `for_view(scope: StreamScope, options: FfiProjectorOptions, view_revision: u64, issued_floor: u64) -> Arc<Self>`
     - `issued_revision() -> Result<u64, RowProjectorError>`
     - `seed_streams(engine: Arc<ClientCoreEngine>) -> Result<(), RowProjectorError>` (acquires Level 1 -> Level 4 via `engine.with_core_ref`)
     - `set_entries(entries: Vec<FfiFeedEntry>, indexes: Arc<CardIndexes>) -> Result<(), RowProjectorError>` (validates aggregate payload bounds before lock; acquires Level 1 -> Level 3 via `indexes.with_core`)
     - `apply_change_batch(batch: ChangeBatch) -> Result<(), RowProjectorError>` (bounded + checked arithmetic)
     - `apply_index_notifications(notifications: IndexNotifications, indexes: Arc<CardIndexes>) -> Result<(), RowProjectorError>` (Level 1 -> Level 3)
     - `refresh_cards(indexes: Arc<CardIndexes>) -> Result<(), RowProjectorError>` (Level 1 -> Level 3)
     - `drain(byte_budget: u64) -> Result<Option<FfiRowBatch>, RowProjectorError>` (preflights candidate `DrainPlan` against hard limits BEFORE mutating `OpQueue` — lossless!)
     - `reset_window(from_revision: u64) -> Result<(), RowProjectorError>`
     - `drain_into_store(store: Arc<FeedReducerHandle>, byte_budget: u64) -> Result<Option<FfiFeedApplyOutcome>, RowProjectorError>` **(fixes R1 P1-3, R2 P1-3 & R3 P1-1 — shared non-mutating `DrainPlan`, hard-bounded & lossless!)**:
       - Acquires Level 1 (`projector`) then Level 2 (`store`) **simultaneously** (strictly ordered 1 -> 2, deadlock-free) so concurrent drains are strictly serialized!
       - **Shared non-mutating `DrainPlan` (`crates/goat2-client-core/src/projection/queue.rs`):**
         ```rust
         #[derive(Clone, Copy, Debug, PartialEq, Eq)]
         pub(crate) enum DrainPlan {
             /// Pop the first `count` whole ops from `self.ops` (`VecDeque<(u64, RowOp)>`).
             WholeOps(usize),
             /// Split the front `Insert`/`ResetWindow` op, taking the last `tail_rows` rows (`1..rows.len()`).
             SplitFrontTail { tail_rows: usize },
         }
         ```
         - `OpQueue::plan_drain(&self, byte_budget: u64) -> Option<DrainPlan>` computes the exact selection non-destructively (pure `&self`, matching `drain`'s exact first-op, sticky-remove group, and tail-row split rules!).
         - `OpQueue::check_drain_plan(&self, plan: DrainPlan, limits: &DrainLimits) -> Result<(), DrainBoundsError>` inspects that EXACT planned selection (`self.ops.iter().take(count)` for `WholeOps`, or the tail slice `&rows[len - tail_rows..]` for `SplitFrontTail`) against ALL hard limits (`MAX_ROW_BATCH_OPS`, `MAX_ROW_BATCH_ROWS`, `MAX_ROW_BATCH_BYTES`, `MAX_REMOVE_IDS_PER_OP`, `MAX_NESTED_ITEMS_PER_ROW`) and `byte_budget <= MAX_ROW_BATCH_BYTES` **BEFORE mutating `self.ops` or advancing `self.issued`/`self.revision`**!
         - `OpQueue::commit_drain(&mut self, plan: DrainPlan) -> RowBatch` consumes that EXACT identical `DrainPlan` and advances `issued`/`revision`. Both `OpQueue::drain` and `RowProjector::try_drain_bounded` share `plan_drain` + `commit_drain` (zero divergence!).
       - If preflight fails (e.g. an indivisible move group or single oversized row exceeds hard limits), returns `Err(RowProjectorError::BatchTooLarge { .. })` **with `OpQueue` and `issued_revision` 100% untouched**. The caller recovers via `projector.reset_window(store.revision())` (or splitting entries / falling back to RN).
       - Only after preflight passes does `drain_into_store` commit the drain and apply the batch to `store`. If `store` returns `Rejected { revision, .. }`, `drain_into_store` immediately calls `projector.reset_window(revision)` inside the same transaction so the next drain deterministically recovers from the store's actual revision, and returns that `Rejected` outcome!
       - Covered by dedicated deterministic tests for concurrent drains, indivisible oversized groups (`BatchTooLarge` preserving queue & revision), split-front-tail oversized rows, and failed-apply `reset_window` recovery!
     - `stats() -> Result<FfiProjectorStats, RowProjectorError>`
- **Stage 2 vs Stage 3 Ownership Boundary (fixes P1-4):**
  - In Stage 2, the shipped production callers (`ThreadFeedNativeAdapter.tsx` and `GoatBotNativeFeed.tsx`) drive `GoatThreadFeedView` via structured JSI batches (`GoatThreadFeedView.tsx` -> `GoatThreadFeedModule` -> `GoatFeedReducerBridge` -> `FeedReducerHandle`), one `FeedReducerHandle` per mounted `GoatThreadFeedView`.
  - `RowProjectorHandle` + `drain_into_store` is exposed, smoke-tested in Swift 6, and ready for Stage 3 direct native socket-to-feed wiring; a view is driven by one owner at a time (future takeover uses `for_view(scope, options, view.revision, issued_floor)` + `seed_streams(engine)`).

### 3. Layer 3 — Eliminating `JSON.stringify(batch)` & Swift/Kotlin Dumb Views

#### 3.1 OTA-Safe Structured JSI Bridge & Immediate Unlinked Fallback (fixes R1 P1-9 & R2 P1-1)
- **Native Modules (`GoatThreadFeedModule.swift`, `GoatThreadFeedModule.kt`):**
  - Export `Constants(["historyRevision": 1, "structuredBatch": true])` / `Constants("historyRevision" to 1, "structuredBatch" to true)`.
  - Export sync `Function("isBackendAvailable") { () -> Bool in FeedReducerRegistry.shared.isRegistered }` (checks only whether a lazy factory reference was registered — runs **ZERO Rust code**!).
  - **iOS (`GoatThreadFeedModule.swift`):** `AsyncFunction("applyRowBatch")` accepts `Either<String, [String: Any]>` (verified against `expo-modules-core@58.0.22` `DynamicDictionaryType.swift:28-36`: `undefined` is omitted and `null` becomes `NSNull`, preserving nested `afterId: null` and missing-vs-null distinction).
  - **Android (`GoatThreadFeedModule.kt` & `android/build.gradle`) — fixes R2 P1-1:** `AsyncFunction("applyRowBatch")` accepts `Either<String, ReadableMap>` (`com.facebook.react.bridge.ReadableMap`, NEVER `Map<String, Any?>`!). Add `compileOnly 'com.facebook.react:react-android'` to `apps/mobile/modules/goat-thread-feed/android/build.gradle` (and minimal stubs in `tests/android/stubs/` for `compile-android.sh`) so `ReadableMap` compiles cleanly in production Gradle and standalone `compile-android.sh`. Verified against `expo-modules-core@58.0.22` `FrontendConverter.cpp:158-171`: `ReadableMap` converts through `jsi::dynamicFromValue` -> `ReadableNativeMap::createWithContents`, which preserves nested `null` (`afterId: null`), missing keys (`hasKey` vs `isNull`), and exact `ReadableType` (`Boolean`, `Number`, `String`, `Array`, `Map`, `Null`) without hitting `AnyFrontendConvert`'s null-object crash!
  - **Freeze Guard (`apps/mobile/src/freezeGuard.test.ts`):** Register reviewed entries for both `goat-thread-feed/ios sync isBackendAvailable` and `goat-thread-feed/android sync isBackendAvailable` (reads one lock-guarded / volatile registry flag in constant time, zero I/O, zero Rust calls).
  - In `GoatThreadFeedView.kt`, a pure helper `readableMapToBridgeMap(map: ReadableMap)` walks `ReadableMap`/`ReadableArray` using `hasKey`/`isNull`/`getType` into a plain Kotlin `Map<String, Any?>` (preserving explicit `null` entries vs missing keys, `Boolean` vs `Double`) before handing to `FeedReducerBackend`, keeping `FeedModel.kt` and `GoatFeedReducerBridge.kt` 100% free of React Native imports!
- **JS View Wrapper (`apps/mobile/modules/goat-thread-feed/src/GoatThreadFeedView.tsx`):**
  - Capability check (explicit, consistent):
    ```ts
    function shouldUseLegacyJsonBatch(): boolean {
      const mod = requireOptionalNativeModule<{ structuredBatch?: boolean }>("GoatThreadFeed");
      // Only serialize JSON when talking to an older pre-refactor native binary that exists without structuredBatch === true.
      return mod !== null && mod.structuredBatch !== true;
    }
    ```
  - On every current native build (`mod.structuredBatch === true`) and every mocked unit test (`mod === null`), `applyRowBatch` calls `view.applyRowBatch(batch)` directly with **ZERO `JSON.stringify(batch)`**!
- **Immediate RN Fallback when `GoatPenRs` is unlinked (`GOAT_MOBILE_LINK_PEN_RS=0`) (fixes P1-9):**
  - Update `apps/mobile/src/native/goatThreadFeedLinked.ts` and `apps/mobile/src/features/goat-bot/goatBotNativeFeedView.ts`:
    - When `requireOptionalNativeModule("GoatThreadFeed")` exposes `isBackendAvailable()`, require `mod.isBackendAvailable() === true` (if `false`, return `false` immediately so `ThreadFeed` and `GoatBotScreen` pick RN on frame 0 with zero flash and zero retries!).
    - If `isBackendAvailable` is absent (older binary or test mock), keep existing behavior.
  - Defense-in-depth in `GoatBotNativeFeed.tsx`: if `view.applyRowBatch(batch)` rejects with `ERR_FEED_BACKEND_UNAVAILABLE`, treat it as terminal and call `onGiveUp()` immediately (never looping 60 retries!).

#### 3.2 Native Dumb Views & Exact Identity / Single-Pipeline Safety (fixes P1-6, P1-7, P1-8, P1-10)
- **WebView URL Guard Relocation (fixes P1-7):**
  - Move `feedIsHttpUrl` into `ios/FeedPolicies.swift` and `android/.../FeedPolicies.kt` so `FeedWebViewPool.swift:117-124` and `FeedWebViewPool.kt:147-155` retain full popup URL protection even with Rust unlinked.
- **Byte-Exact Swift Row Identity (fixes R1 P1-8 & R2 P2):**
  - Add `public struct ExactRowID: Hashable, Sendable` in `ios/FeedModel.swift` comparing/hashing raw UTF-8 bytes (`Array(raw.utf8)`), while exposing `.raw: String` for JS events and `accessibilityIdentifier`.
  - Use `ExactRowID` for `UICollectionViewDiffableDataSource<Int, ExactRowID>`, `FeedModel.positions`, `markdownCaches`, `collapsedOverrides`, `WebViewLru` (`ios/FeedPolicies.swift:82-107`), and `FeedWebViewPool` lookup so canonically equivalent Unicode IDs (`"é"` vs `"e\u{0301}"`) NEVER collide in UIKit snapshots or WebView LRU slots!
- **Single Ordered Mutation Pipeline & Failure Invalidation (fixes P1-6):**
  - Both `GoatThreadFeedView.swift` and `GoatThreadFeedView.kt` serialize ALL batch applications through one serial off-main queue (`decodeQueue` / `decoder`) -> `main` commit pipeline, guarded by a `pipelineGeneration` counter and atomic `BatchSettlement` (answering every Expo `Promise` exactly once — resolving ONLY AFTER `model.commit(delta)` and `UICollectionView`/`RecyclerView` update succeed, or rejecting with `ERR_FEED_BACKEND_UNAVAILABLE` / `ERR_FEED_GONE` / `ERR_FEED_DECODE` / `ERR_FEED_MAIN` / `ERR_FEED_APPLY`).
  - `model.commit(delta)` verifies `delta.fromRevision == model.revision`; if `main` handoff fails, commit throws, or expected revision mismatches, the view **immediately invalidates its backend** (marking it unusable and rejecting further batches with `ERR_FEED_APPLY` so Rust and native mirror can NEVER silently diverge!).
  - On Swift, `GoatThreadFeedView.applyRowBatch` passes `resolve`/`reject` (or `Result<[String: Any], FeedBridgeError>`) to `GoatThreadFeedModule.swift` so errors actually call `promise.reject(code, message)`.
- **Dumb Views (`ios/FeedModel.swift`, `android/.../FeedModel.kt`, `GoatThreadFeedView.swift`, `GoatThreadFeedView.kt`):**
  - Strip ALL duplicated `SCHEMAS`, `FieldType`, `fieldIsValid`, `feedValidateRow`, `LinkedRows`, `Work`, `listInsertions`, UTF-16 surrogate splicing, and `FeedDiff` computation from production `FeedModel.swift` and `FeedModel.kt`!
  - Strip `DiffUtil.calculateDiff` from `GoatThreadFeedView.kt`: execute Rust's precomputed `resetRemovedPositionsDesc`, `resetInsertedPositionsAsc`, `resetReboundPositionsAsc` (for overlapping resets) and `removedPositionsDesc`, `insertedPositionsAsc`, `updatedPositions`, `textUpdates` directly via `notifyDescendingRemovals`, `notifyAscendingInsertions`, contiguous `notifyItemRangeChanged`, and `TailPayload`!
  - Apply `TextLaneDelta.Append` (O(chunk_len) FFI transfer; Swift `String +=` amortized O(chunk_len), Kotlin single-row string append) and `TextLaneDelta.Replace` with ZERO UTF-16 index math in Swift/Kotlin!
  - Keep `FeedReducerBackend` protocol/interface + `FeedReducerRegistry` in `GoatThreadFeedNative`.

#### 3.3 Rust FFI Bridge (`apps/mobile/modules/goat-pen-rs/`)
- `GoatPenRs.podspec`: add `s.dependency 'GoatThreadFeedNative'`.
- `apps/mobile/modules/goat-pen-rs/android/build.gradle`: add `implementation project(':goat-mobile-thread-feed-native')`.
- `apps/mobile/modules/goat-pen-rs/linking.test.ts` **(fixes R1 P2-2 & R2 P1-4):**
  - Assert both dependencies (`GoatThreadFeedNative` and `:goat-mobile-thread-feed-native`).
  - Extend `RUST_ENTRY` regex (`linking.test.ts:40`) to include `FeedReducerHandle`, `RowProjectorHandle`, and `GoatFeedReducerBridge`.
  - Register a **named factory reference** (NO constructor invocation syntax inside `OnCreate`!):
    - Swift (`GoatPenRsModule.swift` `OnCreate`): `FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)`
    - Kotlin (`GoatPenRsModule.kt` `OnCreate`): `FeedReducerRegistry.register(GoatFeedReducerBridge::create)`
    - Neither line matches `RUST_ENTRY` (no `(...)` constructor call on a Rust/Bridge symbol inside `OnCreate`), and behavioral smoke tests prove zero `FeedReducerHandle` allocations occur until the first `applyRowBatch`!
- Add `ios/GoatFeedReducerBridge.swift` & `android/src/main/java/expo/modules/goatpenrs/GoatFeedReducerBridge.kt`:
  - Lazily constructs `FeedReducerHandle()` on first batch (never at launch).
  - Enforces pre-conversion aggregate bounds (`MAX_ROW_BATCH_OPS`, `MAX_ROW_BATCH_ROWS`, `MAX_ROW_BATCH_BYTES`) before allocating UniFFI structs.
  - Converts structured JSI `[String: Any]` / `Map<String, Any?>` (materialized from `ReadableMap` on Android) into `FfiRowBatchInput` preserving exact header validation precedence, missing vs `null` `afterId`, `Boolean` vs `Number`, fractional/large finite `height: Double`, and placing `FfiRowOp.invalid` at the exact `opIndex` of any malformed op!

#### 3.4 TypeScript `validate.ts` / `reducer.ts` & RN Fallback Preservation (fixes R1 P2-3 & R2 P2)
- Extract the lean production row validator (`ROW_SCHEMA`, `isHttpUrl`, `validateRow`) into `apps/mobile/modules/goat-thread-feed/src/validate.ts` (imported by `goatBotNativeRowMapper.ts` and exported by `apps/mobile/modules/goat-thread-feed/index.ts`).
- Remove `export * from "./src/reducer.ts"` from the production barrel `apps/mobile/modules/goat-thread-feed/index.ts` (verified via grep: zero production files import `applyRowBatch`/`emptyFeedState`/`summarizeRows` from `index.ts`; all test harnesses import directly from `./src/reducer.ts`).
- Keep `apps/mobile/modules/goat-thread-feed/src/reducer.ts` re-exporting `validate.ts` alongside the Vitest test-harness reference reducer (`emptyFeedState`, `applyRowBatch`, `summarizeRows`) so zero test imports break, all `#6011` & `#6015` rich-card RN fallbacks remain intact, and `contract.test.ts` pins TS/Rust parity against the expanded `row-batches.json`.

### 4. Golden Cross-Platform Conformance & Verification Plan

1. **Expanded Golden Fixture (`apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json`):**
   - Retain all 9 existing cases (53 steps) and add boundary cases covering:
     - Fractional height `0.5`, large finite height `4294967296`, zero/negative heights
     - Non-empty lane with `base: 9007199254740991` (`MAX_SAFE_INTEGER`)
     - First-error precedence: `remove(["absent"])` at index 0 + malformed `meta: 7` at index 1 -> `unknown_id` at `0`; unsafe `revision` + `fromRevision` gap -> `invalid` at `-1`
     - Unicode canonical equivalence (`"é"` vs `"e\u{0301}"` as distinct rows) and colon IDs (`"local:thr_1:item_1"`)
     - Overlapping `resetWindow` with reordered surviving rows + kind change
2. **Rust Core (`cargo test --locked -p goat2-client-core`):**
   - `projection_contract.rs`: replays every case in `row-batches.json` through production `FeedReducer`, plus full-field round-trip assertions (`meta`, `actions`, fractional/large heights), plus O(N) 3,000-row catch-up batch, 200 streaming appends (verifying incremental `TextLaneDelta::Append`), colon IDs, Unicode equivalence, overlapping reset LIS edit-script replay parity, mixed structural ops, and atomic rollback!
3. **Rust FFI (`cargo test --locked -p goat2-client-ffi`):**
   - `tests/row_batch_ffi.rs`: tests `FeedReducerHandle` (structured `apply_batch_input` first-error ordering, `apply_batch`, `apply_batch_json`, all 5 rejections, poison safety -> `ClientCoreError::Poisoned`, aggregate byte/item/row/op bounds, `u64::MAX` arithmetic safety, 3,000-row catch-up) and `RowProjectorHandle` (`for_view` with `issued_floor`, `seed_streams`, `refresh_cards`, concurrent `drain_into_store` serialization, failed-apply automatic `reset_window` recovery).
   - `tests/bindgen.rs`: deterministic Swift & Kotlin generation, all `row_batch_ffi` symbols present, 0 `async` / `suspend fun`, 0 `Reference.reachabilityFence`.
4. **Real Swift 6 ↔ Rust UniFFI Conformance (`generate-bindings.sh --check` & `build-goat-pen-rs.sh check-host`):**
   - Update both scripts to compile `FeedModel.swift`, `FeedPolicies.swift` (for `feedIsHttpUrl`), `GoatFeedReducerBridge.swift`, and new `FeedReducerConformanceSmoke.swift` with `GoatClientCore.swift` against the real `libgoat2_client_ffi.dylib` / prelinked `GoatClientCoreFFI.framework`!
   - Replays ALL cases of `row-batches.json` via BOTH structured `[String: Any]` dictionaries (exercising the real JSI bridge decoder!) AND JSON, verifies `ExactRowID` Unicode canonical-equivalence isolation (`"é"` vs `"e\u{0301}"`), runs 3,000-row catch-up + 200 streaming appends + `RowProjectorHandle.drainIntoStore` recovery!
5. **Executable Real Kotlin ↔ Rust UniFFI Conformance & Expo `ReadableMap` Tests (fixes R2 P1-1 & R2 P1-5):**
   - **Host JVM Kotlin UniFFI Conformance Script (`apps/mobile/modules/goat-pen-rs/scripts/test-kotlin-ffi.sh`):**
     - Command: `apps/mobile/modules/goat-pen-rs/scripts/test-kotlin-ffi.sh`
     - Builds host `target/debug/libgoat2_client_ffi.{dylib,so}` + generates `expo/modules/goatpenrs/core/goat_client_core.kt` via `generate-bindings.sh`, compiles `FeedModel.kt`, `FeedPolicies.kt`, `FeedJson.kt`, `goat_client_core.kt`, `GoatFeedReducerBridge.kt`, and `apps/mobile/modules/goat-pen-rs/tests/kotlin/GoatFeedReducerConformanceMain.kt` against desktop `jna.jar` (resolved from Gradle cache or downloaded once to `~/.cache/goat2/scratch/goat-pen-rs-jvm-deps/`), and runs `java -Djna.library.path=target/debug` against the **REAL host Rust library**, replaying ALL `row-batches.json` cases + boundary cases (`height: 0.5`, `4294967296`, `base: MAX_SAFE_INTEGER`, first-error ordering, missing vs `null` `afterId`, `Boolean` vs `Number`) + 3,000-row catch-up!
   - **Expo/React Native `ReadableMap` Nested-Null & Missing-Key Robolectric Test (in `apps/mobile/modules/goat-thread-feed/android/src/test/java/expo/modules/goatthreadfeed/GoatThreadFeedViewTest.kt`):**
     - Constructs real `com.facebook.react.bridge.JavaOnlyMap` / `JavaOnlyArray` objects containing `afterId: null`, missing `afterId`, `Boolean` vs `Double`, fractional `height: 0.5`, and exercises `GoatThreadFeedView.applyReadableRowBatch(map)` end-to-end (proving nested nulls never throw and missing vs `null` keys remain distinct!).
   - **Isolated UIKit/Robolectric Harnesses:** Update `tests/ios/` (`TestFeedReducerBackend.swift`) and `tests/android/` (`TestFeedReducerBackend.kt` + `android/src/test/...`) plus `tests/run-ios.sh`, `ios/Tests/run-interactions.sh`, `tests/run-kotlin.sh`, and `tests/compile-android.sh` so UI tests keep compiling cleanly with zero duplicated reducer in production `ios/` or `android/src/main/`.
   - Note on host toolchain: the build host has CommandLineTools (`swiftc`), Rust/kache, and Node/pnpm, but no Xcode Simulator SDK or `kotlinc`/Android SDK; any unrun Simulator or Kotlin JVM check will be explicitly recorded on `NOT RUN:` lines, and exact `headSha` handed off to `thr_9e715430` for Release Hermes iOS Simulator verification (`SIM_STACK_OK`).
6. **Mobile TS/React Suites & Repo Checks:**
   - Vitest suites covering `contract.test.ts` (including linked/unlinked/old-binary/mock matrix and asserting zero `JSON.stringify(batch)` on hot path & zero `LinkedRows`/`SCHEMAS`/`DiffUtil` in native production sources), `linking.test.ts`, `link-state.test.ts`, `goatThreadFeedLinked.test.ts`, `threadFeedNative*`, `ThreadFeed.*`, `GoatBotNative*`.
   - `pnpm --filter @goat/mobile typecheck`, React Compiler / oxlint, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Decisions

| Date | Decision | Rationale |
|---|---|---|
| 2026-12-14 | `RowBody::HtmlRender.height` and `McpApp.height` use `f64` (`is_finite() && > 0.0`); `TextLane.base <= MAX_SAFE_INTEGER` with checked arithmetic | Preserves 100% numeric parity with `contract.ts` / `reducer.ts` (`0.5`, `4294967296`, `base == MAX_SAFE_INTEGER`) with zero `u64` overflow panics (Gate D-1 P1-1, P1-5). |
| 2026-12-14 | `FfiRowBatchInput` + `FfiRowOp::Invalid` at exact op index | Guarantees exact first-error precedence (`header_valid` -> `revision_gap` -> `revision <= from` -> sequential op 0..N) across structured JSI and JSON ingress (Gate D-1 P1-2). |
| 2026-12-14 | Strict global lock hierarchy `RowProjectorHandle (1) -> FeedReducerHandle (2) -> CardIndexes (3) -> ClientCoreEngine (4)` + atomic `drain_into_store` with `reset_window` recovery | Eliminates concurrent drain reordering/loss, deadlocks, and unrecoverable `ChangeGap` on takeover (Gate D-1 P1-3, P1-4). |
| 2026-12-14 | Incremental `TextLaneDelta::Append` / `Replace` + Rust-computed overlapping-reset LIS edit script | True O(chunk_len) streaming across UniFFI (no quadratic string copying) and removes Android `DiffUtil` completely (Gate D-1 P1-10, P2-1). |
| 2026-12-14 | `ExactRowID` (UTF-8 byte-exact) on iOS + single serial pipeline with expected-revision check & backend invalidation on commit failure | Prevents UIKit diffable-snapshot crashes on Unicode canonical equivalents (`é` vs `e\u0301`) and prevents Rust/mirror divergence (Gate D-1 P1-6, P1-8). |
| 2026-12-14 | Move `feedIsHttpUrl` to `FeedPolicies.swift` / `FeedPolicies.kt` | Preserves independent WebView popup URL protection even with Rust unlinked (Gate D-1 P1-7). |
| 2026-12-14 | `Either<String, Map/Dict>` in `GoatThreadFeedModule` + `structuredBatch: true` + `isBackendAvailable()` + terminal `ERR_FEED_BACKEND_UNAVAILABLE` in `GoatBotNativeFeed` | Eliminates `JSON.stringify(batch)` on all current builds, stays OTA-safe in both directions, and falls back to RN immediately when `GoatPenRs` is unlinked with 0 retries (Gate D-1 P1-9). |
| 2026-12-14 | Prefix FFI records/enums as `Ffi*` in `row_batch_ffi.rs` | Prevents Swift/Kotlin symbol collisions with `GoatThreadFeedNative` types while keeping exhaustive compile-time conversions to `goat2-client-core` (Gate D-1 P1-10). |

| 2026-12-14 | Android `Either<String, ReadableMap>` + `readableMapToBridgeMap` helper | Avoids `expo-modules-core@58.0.22` `AnyFrontendConvert` crash on nested `afterId: null` while keeping `FeedModel.kt`/`GoatFeedReducerBridge.kt` free of RN imports (Gate D-1 R2 P1-1). |
| 2026-12-14 | Dual validation (`FeedRow::validate()` projector-safe vs `FeedRow::validate_for_ingress()` feed-ingress) + Android `Long` counts/revisions | Preserves `projection_projector.rs:1199-1215` while matching `reducer.ts` ingress parity and avoiding Android `Int` truncation (Gate D-1 R2 P1-2). |
| 2026-12-14 | Shared non-mutating `DrainPlan` (`WholeOps(usize)` / `SplitFrontTail { tail_rows }`) in `OpQueue` | Exact lossless hard-bounds preflight over `VecDeque<(u64, RowOp)>` and tail-split ops before consuming or advancing revision (Gate D-1 R2 P1-3, R3 P1-1). |
| 2026-12-14 | Named factory reference (`GoatFeedReducerBridge.make` / `GoatFeedReducerBridge::create`) in `OnCreate` + host JVM `test-kotlin-ffi.sh` | Satisfies `linking.test.ts` zero-Rust-at-launch regex without closure false positives and gives an executable host JVM Rust↔Kotlin UniFFI conformance route (Gate D-1 R2 P1-4, P1-5). |
| 2026-12-14 | Enforce `MAX_SAFE_INTEGER` on live projector `TextReplaced`/`TextAppended`/`seed_streams` + pre-lock FFI bounds on `Change` & `IndexNotification` batches | Eliminates repeated `RejectedAndReset` loops at 2^53 and prevents unbounded pre-lock allocations in `row_batch_ffi.rs` (Code Audit #1 P1-1, P1-2). |
| 2026-12-14 | Bounded off-main Android `ReadableMap` copy, pre-allocation row-budget checks in Swift/Kotlin bridges, and latched terminal pipeline failure | Prevents main-thread traversal / OOM before budget checks and stops empty rev-0 backend resurrection after commit/poison failure (Code Audit #1 P1-3, P1-4). |
| 2026-12-14 | Zero-copy `StagedAppend` in Rust `FeedReducer` + in-place Swift `TextLane.value.append` + two-pass `ResetWindow` validation + exact UTF-8 byte counting + relative `keep_tail` | Eliminates O(M^2) streaming string clones on both Rust and Swift, matches `reducer.ts` first-error precedence on malformed `ResetWindow`, and fixes saturated `Utf16Text::keep_tail` (Code Audit #1 P1-5, P2-6..P2-11). |
| 2026-12-14 | Private `ReadableBudget` traversal helpers behind 1-arg `internal` entry, `backendLock` sync, separate key/value budgets, `StreamKind::Other.name` pre-lock bounds, atomic `seed_streams` tick | Resolves Kotlin visibility compile error, closes custom `StreamKind::Other` pre-lock bypass, removes main/decoder backend race, preserves full 32 MiB value budget, and makes `seed_streams` error path atomic (Code Audit #1 R2 P1-1..P1-2, P2-1..P2-2; Code Audit #2 P2-1). |

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `goat/0f17207d` | Stage 2 lane | Mobile feed reducer Rust SSOT & zero-JSON RowBatch bridge | `6e95f74899` → `b6da259b15` → Audit R2 fixes |

## Verification Proofs

### Gate D-1 Design Audit (`codex / gpt-6.3-astra`, `high`/`default`, `role: "review"`)
- Thread `thr_c8946ba36c23a67881be2aa4ad072923`: Round 4 **PASS (0 P0/P1)** on Revision 4 design (`34cb47ba6538`).

### Code Auditor #1 (`codex / gpt-6.3-astra`, `high`/`default`, `role: "review"`)
- Thread `thr_a4c5c8fbc0516c3847a33a91bd9d6711`:
  - Round 1 on `6e95f74899`: **BLOCK (0 P0, 5 P1, 6 P2)** — all resolved in `b6da259b15`.
  - Round 2 on `b6da259b15`: **BLOCK (0 P0, 2 P1, 2 P2)** — Kotlin `ReadableBudget` visibility, `StreamKind::Other.name` pre-lock byte accounting, `backendLock` sync, separate key/value budgets — all resolved in current commit.

### Code Auditor #2 (`codex / xai/grok-4.7`, `high`, `role: "review"`)
- Thread `thr_a5f375b4d33ad0feb60d4f95eb145d69`:
  - Round 1 on `b6da259b15`: **PASS (0 P0, 0 P1, 2 P2)**. Also fixed Grok P2-1 (`seed_streams` atomic tick increment) in current commit; fresh re-audit scheduled on final HEAD.

### Local Verification (Post-Audit-R2 Fixes)
- `cargo test --locked -p goat2-client-core -p goat2-client-ffi`: **PASS** (0 failures; all 10 `projection_contract` tests including 60-step fixture & `large_prefix_streaming_appends_avoid_quadratic_copy_and_rollback_atomically`, 33 `projection_projector` tests, 4 `row_batch_ffi` tests including `projector_rejects_unsafe_live_offsets_and_enforces_prelock_bounds` with `StreamKind::Other` on both `TextReplaced` and `TextAppended`, `bindgen`, `projection_golden`, `projection_stress`).
- `cargo clippy --locked -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings`: **PASS** (0 warnings).
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: **PASS** (`check: deterministic`, `smoke: ok`, `check: Swift 6 smoke test passed` — 60 fixture steps, `ExactRowID`, 3,000-row catch-up).
- `apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh check-host`: **PASS** (`verified: 253 global UniFFI functions`, panic probe status 2, `expo-sqlite` `-all_load` link + Swift 6 smoke passed).
- `swiftc -frontend -parse` on all 13 touched `.swift` files: **PASS** (`13/13 OK`).
- Mobile Vitest (8 targeted suites: `contract.test.ts`, `GoatThreadFeedView.test.tsx`, `linking.test.ts`, `freezeGuard.test.ts`, `goatThreadFeedLinked.test.ts`, `GoatBotNativeFeed.test.tsx`, `goatBotNativeRowMapper.test.ts`, `ThreadFeedNativeAdapter.test.tsx`): **PASS** (`101/101`), plus `link-state.test.ts` (`7/7`).
- `pnpm --filter @goat/mobile typecheck`: **PASS** (0 errors).
- `pnpm lint:oxlint` on all 15 touched `.ts`/`.tsx` files: **PASS** (0 warnings, 0 errors).
- `node scripts/react-compiler-bailouts.ts` on all 6 touched production mobile `.ts`/`.tsx` files: **PASS** (`CLEAN`, 0 bailouts).
- `pnpm check:ratchets`: **PASS** (`rust-production-unwrap-expect: 1942 / 1943`, 0 regressions).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.

### Unrun Checks (`NOT RUN:`)
- `NOT RUN:` Release Hermes iOS Simulator E2E build & screenshot upload — no Xcode Simulator SDK (`iphonesimulator`) on build host; exact `headSha` handed off to `thr_9e715430` (`SIM_STACK_OK`) before merge.
- `NOT RUN:` `apps/mobile/modules/goat-pen-rs/scripts/test-kotlin-ffi.sh` — exited `77` (`kotlinc not found on PATH`).
- `NOT RUN:` Android Gradle / Robolectric test suite (`GoatThreadFeedViewTest.kt`) — no Android SDK / Gradle toolchain on build host.

## Open Gaps

1. Final Dual Independent Code Auditor PASS sign-off on exact final HEAD (`gpt-6.3-astra` + `xai/grok-4.7`).
2. Release Hermes iOS Simulator verification + screenshot upload (`SIM_STACK_OK`) via `thr_9e715430` after PR handoff.
