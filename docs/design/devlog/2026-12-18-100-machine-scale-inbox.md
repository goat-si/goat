# 2026-12-18 — 100-Machine Fleet Scale, 100% Inbox Completeness & Paged Fleet Visibility

- **Branch**: `feat/opt-18-100-machine-scale-inbox`
- **Base (stacked)**: `goat/b48cd47f` (`560114b6a8096e47f7a5d5babb05c3870adee903`, PR `#6386`)
- **Work commits**:
  - `51b0d773b46e6a9d2e85ab60fa88407780410891` — initial implementation + 100-machine scale tests
  - `28ed6c5d6caaa1dc40d5174584afb97bebf5b50b` — Round 1 review P1 fixes (12 P1 + P2 schema + P3 clean-room comments)
  - `7261e28f329f311330e788d9eda5db68277b33b9` — Round 2 review P1 edge-case fixes (9 P1)

## Problem & Audit Findings

Scaling GOAT 2 to 100 connected machines (10,000–20,000 total threads) while keeping initial shell bootstrap tiny and mobile live connections capped at `MAX_LIVE_MACHINES = 3` exposed four architectural gaps:

1. **Eviction of `needs_you` and active cards past `REMOTE_CARDS_CAP`**:
   - `crates/goat2-mesh/src/cards.rs` ranked `NeedsYou`, `Running`, and `Queued` in one boolean tier, ignored `card.needs_you` / `open_resends` on `Idle`/`Failed` statuses, and protected only explicit pins during eviction.
   - `crates/goat2-thread-store/src/remote_card_cache.rs` evicted idle/failed cards without checking `needsYou`, `openAsks`, `openResends`, or `activeRunId`, and lost partial-coverage accounting across restarts.
2. **O(20,000) full-fleet clones and broadcast-lag risk on Hub inbox fan-in**:
   - `crates/goat2-host-ws/src/ws/feeds_inbox.rs` subscribed to the full `RemoteEvent` broadcast channel and called `hub.answer(None)` on every remote card update across all 100 peers, cloning all held cards on quiet streaming ticks.
3. **Dropped Hub-forwarded remote pending requests in client runtime**:
   - `packages/client-runtime/src/state/decisionInbox.ts` (`listedFeedItems`) required `item.pending !== undefined` for `source === "pending_request"`, silently dropping Hub-projected remote approvals/questions/handoffs (which arrive with `pending: undefined`, `from.host`, and `from.threadId`) for all 97+ peers outside `MAX_LIVE_MACHINES = 3`.
   - Desktop's `apps/web/src/inbox/feed.ts` fell back to synthetic item IDs with `responseCapability: "live"` for truncated remote summaries lacking authoritative `pending`/`dock` `requestId`.
4. **All-threads discoverability beyond initial shell windows**:
   - `ProjectCardRequest` only supported per-project `Next` (ordinary roots) and non-empty `Search` (cloning all fleet cards), with no cursor-paged all-threads / per-machine / status listing capability or explicit partial-coverage reporting when a peer exceeds `REMOTE_CARDS_CAP`.

## Fail-First (RED) Reproductions Proven Before Fix

1. `crates/goat2-mesh/src/cards_tests.rs` (`needs_you_and_running_cards_are_never_evicted_past_cap`): failed RED (`live projection evicted protected card ask-old`).
2. `crates/goat2-thread-store/src/remote_card_cache/tests.rs` (`evict_lru_cards_preserves_idle_card_with_needs_you_or_open_resends`): failed RED (`LRU eviction must never drop needs_you/open_resends cards: ["idle-new"]`).
3. `packages/client-runtime/src/state/decisionInbox.test.ts` (`surfaces 100/100 machines' Hub-projected remote pending_request items (including machine #95) over a single Hub connection`): failed RED (`expected +0 to be 100`).

## Architecture & Key Decisions

- **3-tier protection + hard overflow ceiling (`crates/goat2-mesh/src/cards.rs`, `crates/goat2-thread-store/src/remote_card_cache.rs`)**:
  - Priority tiers: `TIER_INBOX = 2` (`NeedsYou`, `needs_you.is_some()`, `open_asks > 0`, `open_resends > 0`), `TIER_ACTIVE = 1` (`Running`, `Queued`, `active_run_id.is_some()`), `TIER_QUIET = 0`.
  - Quiet cards are evicted first; protected cards are retained above `cap` up to an explicit `protected_cap` (`cap + MAX_PROTECTED_OVERFLOW`, default `+2,048` per machine) with inbox strictly prioritized over active, explicit `omitted_protected` accounting, refill-on-settlement, and pin-rotation ceiling enforcement.
  - Same-`card_seq` promotion admits omitted (non-removed) protected/pinned cards and refreshes omitted inbox parent metadata while preserving tombstone rejection.
  - Bounded `InboxParentMeta` (`title`, `bot_id`) preserves parent context across live eviction (including child-triggered parent eviction), replay, and parent updates, cleaning up on final child resolution.
  - SQLite LRU eviction protects `needsYou`, `openAsks`, `openResends`, and `activeRunId`, enforces the same hard protected ceiling, and persists `omitted_count` in `remote_machines.counts_json` across restarts (hydrated via `RemoteLinks::open` -> `RemoteCards::hydrate_detached_with_omitted`, reset on full snapshot).
- **O(M + K) Hub Inbox Fan-In (`crates/goat2-mesh/src/remote.rs`, `crates/goat2-host-ws/src/ws/feeds_inbox.rs`)**:
  - `RemoteCards::inbox_snapshot()` iterates only reachable peers with `inbox_len() > 0` and collects only `needs_you` cards plus `InboxParentMeta`.
  - `RemoteCards::watch_inbox()` provides a dedicated `watch::Receiver<u64>` that participates in Client-Gated Star (`subscriber_count` / `subscriber_seq`), wakes only on inbox/reachability changes (0 wakeups on quiet card churn), and eliminates broadcast-lag drops.
- **Canonical Client-Runtime Inbox & Safe Desktop Projection (`packages/client-runtime/src/state/decisionInbox.ts`, `apps/web/src/inbox/feed.ts`, `apps/web/src/inbox/InboxDecisionDetail.tsx`)**:
  - Accepts Hub-forwarded remote `pending_request` items (`from.host` + `from.threadId`), machine-qualifies `parentRef` on Hub-relayed items while keeping raw `parentRef` on direct connections, selects one deterministic relay Hub per canonical `(ownerNodeId, rawThreadId)` across loaded feeds and shell hints, reconciles multi-ask `remoteOpenAsks` on direct-loading shells, and deduplicates loaded requests canonically.
  - Marks truncated Hub-forwarded remote approvals without authoritative `pending`/`dock` `requestId` as `not_resumable` and refuses synthetic approval submission on Desktop.
- **Cursor-Paged Fleet Listing & Compact Digest Search (`crates/goat2-contracts/src/subscribe/project_cards.rs`, `host_frame_status.rs`, `crates/goat2-host-ws/src/ws/project_pages_list.rs`, `packages/goat2-client/src/projectPages.ts`, `hostClient/connection.ts`, `hostClient/frames.ts`, `packages/client-runtime/src/goat2/searchMethods.ts`, `shellMethod.ts`)**:
  - Added `ProjectCardRequest::List` (`fleet_thread_pages/1`, advertised via `host_status.fleetThreadPages` and `phone_hello.hello.capabilities`) and `ProjectCardPage.omitted_count` (omitted when zero so wire budgets stay unchanged).
  - Bounded O(limit) `TopKSelector` with boxed `FleetCard::Owned(Box<ThreadCard>)` and atomic `RemoteCards::visit_cards_with_omitted` (single lock for machine validation, card visitation, and scoped omission counts).
  - List cursors bind effective remote scope (`includeRemote && !localOnly`), node, status, sort, and query; search cursors bind a compact SHA-256 digest of `(query, canonical_scopes, include_remote)` so even 200-scope searches stay under 256 chars.
  - `ProjectCardPager` enforces negotiated `fleetListSupported` (cleared on disconnect/reset), isolates list flights with a monotonic `listGeneration`, and validates raw response cards + page headers before live-update filtering and acceptance.

## Independent Review (`gpt-6.3-astra`, `reasoningEffort: "high"`, `serviceTier: "default"`)

- **Round 1** on `51b0d773b46e`: 0 P0, 12 P1, 5 P2/P3. All 12 P1s + P2 schema agreement (`limit` non-null `u32`) + P3 clean-room comments fixed in `28ed6c5d6caa`.
- **Round 2** on `28ed6c5d6caa`: 0 P0, 9 P1 edge cases (protected overflow refill on settle, pin rotation ceiling, previously omitted parent recovery + same-seq refresh, per-thread multi-Hub relay selection, direct-loading multi-ask reconciliation, persisted SQLite `omitted_count` across restart, atomic `visit_cards_with_omitted`, SHA-256 compact search cursor for 100–200 scopes, raw list card payload validation). All 9 P1s fixed with regression tests in `7261e28f329f`.

## Verification Proofs (Fresh on `7261e28f329f`)

- `CARGO_BUILD_JOBS=4 cargo test -p goat2-mesh --lib`: **234 passed, 0 failed**
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-thread-store --lib remote_card_cache`: **17 passed, 0 failed**
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-host-mesh remote_links`: **12 passed, 0 failed**
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-host-ws --lib push_budget`: **31 passed, 0 failed** (includes 100-machine × 200-thread = 20,000-thread scale test, 0-frame quiet-churn inbox silence test, `omittedCount` partial-coverage test, 200-scope compact cursor continuation test, and capability advertisement test)
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-host-ws --lib subscribe_inbox_merges_remote`: **1 passed, 0 failed**
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-host-ws --test wire_budget`: **6 passed, 0 failed** (within all budgets)
- `CARGO_BUILD_JOBS=4 cargo test -p goat2-contracts --test generated`: **7 passed, 0 failed**
- `CARGO_BUILD_JOBS=4 cargo clippy -p goat2-contracts -p goat2-mesh -p goat2-thread-store -p goat2-host-mesh -p goat2-host-ws --all-targets -- -D warnings`: **0 warnings, 0 errors**
- `cargo fmt --check`: **0 diffs**
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client test`: **274 test files, 2,616 tests passed, 0 failed**
- `pnpm --filter @goat2/client-runtime typecheck && pnpm --filter @goat2/client-runtime exec vp test run src/state/decisionInbox.test.ts src/goat2/shellMethod.projectPages.test.ts`: **48 passed, 0 failed**
- `pnpm --filter @goat/mobile typecheck && pnpm --filter @goat/mobile exec vp test run src/state/steadyShells.test.ts src/features/decisions/useDecisionInbox.test.tsx`: **74 passed, 0 failed**
- `pnpm --filter @goat2/web typecheck && pnpm --filter @goat2/web exec vitest run src/inbox/feed.test.ts src/inbox/InboxScreen.test.tsx`: **33 passed, 0 failed**
- `pnpm lint:oxlint`: **0 warnings, 0 errors** (13,219 files)
- `pnpm check:ratchets`: **all pass**
- `node scripts/check-discipline.ts origin/goat/b48cd47f HEAD`: **`discipline: 0 finding(s)`**
- `git diff --check`: **clean**
- `.dSYM` count in `target/debug/deps`: **0**

## NOT RUN

- `NOT RUN:` Full Rust workspace test suite (`cargo test --workspace`) and full `apps/web` / `apps/mobile` test suites (targeted affected crates/packages verified; full CI left for PR checks per instructions).
- `NOT RUN:` iOS Simulator / Android emulator Release Hermes boot (zero production files modified under `apps/mobile/src/**`; only `apps/mobile/src/state/steadyShells.test.ts` touched, which is exempt under `AGENTS.md` §8).
- `NOT RUN:` Live multi-host Pen 2 hardware soak test across 100 physical hosts (verified with deterministic in-process 100-machine × 200-thread router + mesh + client-runtime harness tests).
