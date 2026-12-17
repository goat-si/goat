# Board "Needs you": person Resolve/Dismiss, departed members, stale items

## Goal
The person can clear Board "Needs you" items from Web, Desktop and Mobile, including boards that live on another
machine. A cleared item stays cleared after a refresh, reconnect or app restart, and on every other open client.
Items from members who already left the board, or who reported `done` afterwards, are marked stale. They leave
the "Needs you" count and can be cleared in one click. Quick steer appears only for members who can still receive
it. Every author shows a readable name (thread title, then `@alias`, then a short id), never a raw `bmb_…` hash.

Reported symptom (owner screenshot, 2026-12-18): header `1 working · 1 members · Outcomes 6 · Needs you 10`.
Ten `blocked`/`ask` cards came from members that had posted `done` and left (`active: false`). Each card showed
a raw `bmb_e4c0…` id and a Quick steer that could not reach anyone. There was no way to clear a card.

Class: **C4**. It changes a public wire contract (`BoardReadResult`, host status, phone capability), lets the
person write board state (receipts), and adds a mixed-version path across machines.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e7fea6aa2c8` (2026-12-18, includes Board v2 #6240). All findings below are inferred from
reading code at that commit.

- **R1, the person cannot resolve.** `crates/goat2-board/src/store/ops_admin.rs:351` (`ack`) refuses every caller
  without a membership (`only a member thread acknowledges`). WS `BoardWsAction::Ack` runs as `BoardCaller::Person`
  (`crates/goat2-host-ws/src/ws/board_actions.rs:60`), so the person's ack always fails. The contract comment in
  `crates/goat2-contracts/src/board_ws.rs:18` says so. The only human path is a settling reply, which no UI offers.
- **R2, resolved receipts never reach a client.** Host code never constructs `BoardUpdate::Receipt`. The WS live
  view sends events, members, plan, summary and channels only (`crates/goat2-host-ws/src/ws/board.rs`
  `catch_up`/`send_event`). `BoardReadResult` carries no receipts (`crates/goat2-contracts/src/board.rs:586`).
  Even an agent's `board.ack {state: "resolved"}` therefore never clears the person's view, and anything the client
  learned is lost on reload. Both clients already settle an event on any `resolved` receipt
  (`apps/web/src/features/board/boardModel.ts:170`, `crates/goat2-client-core/src/projection/board/scope.rs:641`).
- **R3, departed members lose their names.** The web store loads members with `includeInactive: false` and filters
  out inactive rows (`apps/web/src/features/board/boardState.ts` `withMembers`, `loadFirst`, `catchUp`,
  `refreshMembers`). `withMember` and `member_left` drop them too (`boardModel.ts:91`). `BoardOverview.tsx`
  `memberDisplay` then falls back to `formatMemberFallback(memberId)`. That shortens only `thr_` ids, so `bmb_…`
  shows raw. Mobile passes `memberDisplay(id, title)` (`id.slice(0, 12)`) over active members only
  (`apps/mobile/src/features/board/useMobileBoard.ts` `readBoardSnapshot`, `boardPresentation.ts`).
- **R4, dead actions.** `apps/web/src/board/AttentionStrip.tsx:111` renders Quick steer for every member author,
  active or not. `BoardStore.sendLock` then refuses it as `inactive`. Mobile `MobileBoardAttention.tsx` shows only
  the text and `#seq`, with no author and no action.
- **R5, no stale policy.** A later `done` (without `replyTo`) or a leave never settles that member's open
  `blocked`/`ask` items, so they stay in the count indefinitely.
- Remote boards: `crates/goat2-host-ws/src/ws/remote_board.rs` relays the person's `BoardWsAction` frames verbatim
  to the owning machine's WS, which runs them as that machine's person. `compat_v1_frame` rewrites or refuses
  v2-only inputs for peers without `board/2`. `Ack` passes unchanged.

## Decisions (plan)

- **D1, the person resolves through `board.ack` (store).** The person may call `ack` with `state: resolved` only.
  The event must ask for attention (`ask`, `blocked`, `emergency` or `urgent`) and must not be authored by the
  person. The store records it as the **board owner membership's** receipt, advancing the owner's receipt or
  creating it at `resolved` when the owner was not a recipient. The person stands for the owner thread on the
  owner's own board. Any `resolved` receipt already settles the item in both clients, and the existing
  `RecordBody::Receipt` journals it, so `FORMAT_VERSION` stays 1 and `apply_receipt` replays it from a snapshot or
  journal tail. The call is idempotent: an already resolved receipt is returned unchanged. A person ack with
  `read` is `invalid_input`. A board without an owner membership refuses with `invalid_input`. Resolving an event
  removes the owner's own pending delivery of it, because resolved means nobody needs to act. Known limit: a
  resolve is not an answer, so a member parked on `untilAnswerTo` for that ask keeps waiting until its timeout.
  Members that left have no waiters (`leave` cancels them).
- **D2, resolutions survive a reload (read contract).** `BoardReadResult` gains an optional
  `resolvedReceipts: BoardDeliveryReceipt[]` field (skipped when empty). Reads by the person, other than `compact`
  reads, fill it with the resolved receipts of the returned events. Thread reads (MCP, peer) are unchanged, so
  agent tokens and the 8 KiB compact budget stay the same. Older clients ignore the field because
  `BoardReadResult` has no `deny_unknown_fields`, and the mobile FFI snapshot decodes `wire::BoardReadResult`.
- **D3, live receipts (host-ws).** `BoardEffects` gains `receipt_committed(board_id, receipt)` with a no-op
  default. `store_service.ack` fires it after a commit. The WS `BoardHub` keeps one `tokio::sync::broadcast`
  per watched board. `watch_board` catches up the event stream first, then sends `BoardUpdate::Receipt`, an
  existing v1 variant every client already decodes. This covers person and agent acks alike. A lagged or missed
  receipt is reconciled by D2 on the next load (best effort, like the rest of the effect hub).
- **D4, admission and remote boards (WS).** WS `Ack` takes `begin_board_write` Hub admission like other person
  writes. Remote boards use the existing relay, and the owning machine records the receipt and pushes it back
  through its own live view. An older owning host answers `forbidden` (R1), and the client shows "Update that
  machine to clear items from here" in place of a generic failure.
- **D5, capability.** A new phone capability `board_resolve/1` and host status bit `boardResolve` (desktop/web,
  skipped when false) tell clients the host accepts a person resolve. Clients show Resolve only when the host
  they talk to advertises it. Remote boards use the local bit plus the D4 fallback message.
- **D6, stale policy (both clients, same rule).** An attention item is **stale** when its author is a member who is
  no longer active (left, or replaced by a newer membership), or who posted `done` after the item's newest
  unresolved event. Emergencies are never stale. Stale items stay visible in a folded "From members who left or
  finished" group with a per-item Resolve and one "Clear all". They are excluded from the "Needs you" count,
  badge, tab pills and outcome `needs_you` status. Nothing is resolved automatically, so the person decides and
  the store records only what the person chose.
- **D7, Web/Desktop.** Members load with `includeInactive: true`. The view keeps `members` (active, unchanged
  semantics) and a new `formerMembers`, and `member_left` moves the row there. Author display is the card title,
  then `@alias`, then a short id (`bmb_e4c0…1f2a`, with the full id as a tooltip). `AttentionItem` gains
  `eventIds` (every unresolved attention event in the conversation) and `stale`. `BoardStore.resolve(items)` acks
  each event id in sequence, staying within the connection's 4 in-flight actions. The item is held as resolving,
  and a failure keeps it with an inline error. A receipt from the answer is applied at once. Quick steer appears
  only when the author is an active member.
- **D8, Mobile.** `readBoardSnapshot` reads members with `includeInactive: true`. It passes active members to the
  projector and keeps inactive ones for labels, and it passes the concatenated pages' `resolvedReceipts` as the
  snapshot `receipts` (an existing FFI field, so no native bridge change). The controller gains
  `resolve(eventIds)`, which acks each event and applies the returned receipt as a `receipt` update to the
  projector. `MobileBoardAttention` shows the author, a Resolve per item and the stale group with Clear all. The
  board entry's "needs you" count uses the actionable (non-stale) count.
- **D9, copy.** New strings: Resolve, Clear all, the stale group title, "Left the board", the resolving and failed
  states, and the update-needed message. They go into all 9 web locales (`pnpm check:i18n`) and the mobile board
  catalog (`pnpm --filter @goat/mobile sync:board-i18n`).

## Plan review (gpt-6.3-astra, high, default tier) and revised decisions

Round 1 answered `PLAN: CHANGES` with four P1s. Each was checked against the code and taken:

- **P1, an owner receipt adds an answer target.** `crates/goat2-board/src/store/ops.rs` collects `untilAnswerTo` targets
  for broadcast and channel asks from `index.receipts.keys()`, so a receipt the owner never had would make the owner
  a target. **D1 revised:** the person's resolve is journaled as `RecordBody::Receipt { person: true }` and indexed
  in `EventIndex::person_resolved`, apart from `receipts`. Deliveries, pending work and wait graphs never see it.
  Clients still receive it as the owner membership's `resolved` receipt. The owner's own pending delivery is left
  alone, so a resolve no longer drops it.
- **P1, a reconnect misses resolutions of older events.** The web catch-up reads only after its cursor.
  **Added:** after a reconnect, `BoardStore.recheckResolutions` reads the unresolved attention events again by
  `seq` (at most 200) and applies their `resolvedReceipts`. On the host side, a live view whose receipt backlog
  lagged ends with a `resync`.
- **P1, staleness judged by the newest author.** **D6 revised:** each event is judged on its own. An item is stale
  only when every unresolved event in it is stale, and Clear all resolves only the stale event ids. Authors the view
  does not know stay actionable.
- **P1, mobile settled differently.** The client-core projector settled only on `answer` replies and counted the
  person's own asks. **Aligned with web:** `answer`, `done` and `decision_ref` replies settle, and person-authored
  posts never ask (`crates/goat2-client-core/src/projection/board/scope.rs`).
- P2s fixed: departed names fall back to title, then `@alias`, then a short id on both clients (the mobile timeline
  already reads aliases from `patch.members`, which now holds departed rows). There are tests for operate scope and
  for older-host fallback copy. Mobile gates Resolve on `canOperateThread` and a writable board.
- P2 kept open: compaction rewrites only events, and the Hub archive replicates journal lines, so receipts
  (member and person alike) survive a compaction only in the snapshot. This was already true for member receipts.
  See Open Gaps.

## Code review round 1 (gpt-6.3-astra, high, default tier): 0 P0 / 3 P1, all fixed

- **P1, older builds misread the person record.** A `person: true` flag on `RecordBody::Receipt` would be ignored by
  an older decoder and replayed as the owner's delivery receipt. **Fixed:** a separate record kind,
  `RecordBody::PersonResolved`. An older store fails to decode it and opens the board read-only (`CorruptJournal`,
  no truncation, because the line is valid JSON). That is the same fail-closed path Board v2 channel records use.
  Hub replication also requires a new mesh capability, `board/resolve`
  (`crates/goat2-host-core/src/mcp/remote_dispatch/fleet_hub.rs`). Known limit: an older build that opens a
  snapshot written after a compaction drops `personResolved`. The item asks again there and nothing is
  misdelivered.
- **P1, a receipt could overtake its event.** **Fixed:** `watch_board` takes the pending receipts before a
  catch-up and sends them only after it succeeds. Receipts committed during the catch-up wait for the next round,
  and a backlog over 256 ends the subscription with a `resync`. The new test
  `a_watcher_always_gets_the_event_before_its_receipt` in `crates/goat2-host/tests/board_ws.rs` checks this.
- **P1, reconnect re-check too narrow.** **Fixed:** every unresolved attention event is read again in batches of
  200. A lost place resyncs, a passing failure retries twice at 2 s, and an owning machine without seq reads stops
  quietly. Test: `boardState.resolve.test.ts` "re-reads every unresolved item…" (250 items, batches `[200, 50]`).
- P2s fixed: `lookupSeq` keeps the `resolvedReceipts` it reads. The store test now forces real journal-tail replay
  (it restores the snapshot from before the resolve) and a real compaction (the retention floor moves to the
  blocked event's seq), and it checks that the record on disk has kind `person_resolved`.
- P2s kept open (fix forward, Open Gaps): mobile outcome and channel rows from the projector still count stale
  items, and a rejoin replaces the former membership row by thread key on mobile.

## Code review round 2 (gpt-6.3-astra): 0 P0 / 1 P1, fixed

- Round 2 confirmed that the receipt ordering, bounded retries, batched reconnect re-check and Hub capability
  gate are correct.
- **P1, downgrade through a snapshot.** An older build that opens a snapshot covering a `person_resolved` record
  skips the record during recovery. Its journal scan then stops at that line, so later events vanish from its reads
  and a compaction could drop them. **Fixed:** a board that holds a person resolution writes snapshot `v: 2`
  (`SNAPSHOT_PERSON_RESOLVED_VERSION` in `crates/goat2-board/src/store/records.rs`), and this build reads versions
  1 and 2. Older stores treat any snapshot above 1 as a future format and open the board read-only. Boards without
  a person resolution keep writing `v: 1`. The two existing tests that fake a future snapshot now use `v: 3`. The
  regression `a_board_with_a_person_resolution_writes_a_snapshot_older_stores_refuse` checks `v` stays 1 before
  the resolve and becomes 2 after a resolve and a later post, and that this build reopens writable with the later
  event readable.
- Close-out of that P1: **CODE: 0 P0 / 0 P1** at `8f340909154d` (no remaining writable recovery path). Its P2 is
  fixed: `plan.json` keeps a version ceiling of 1 (`sync_plan_file`), tested by
  `a_v2_plan_file_is_still_a_future_format`.

## Surfaces touched
| Layer | Files |
|---|---|
| Store | `crates/goat2-board/src/store/{ops_admin,ops}.rs` (+ tests) |
| Contract | `crates/goat2-contracts/src/{board.rs,board_ws.rs,subscribe/host_frame_status.rs}`, `packages/contracts-rs` (blessed) |
| Host | `crates/goat2-host-ports/src/board/{mod,effects,store_service}.rs`, `crates/goat2-host-ws/src/ws/{board,board_actions,phone,feeds_status}.rs` |
| Web/Desktop | `apps/web/src/features/board/*`, `apps/web/src/board/{AttentionStrip,BoardOverview,boardPresentation,BoardTimeline}.tsx/ts`, `board.css`, `apps/web/src/i18n/translations/*/board.json` |
| Mobile | `apps/mobile/src/features/board/{useMobileBoard.ts,MobileBoardAttention.tsx,MobileBoardHost.tsx,boardPresentation.ts}`, `apps/mobile/src/state/goat2PhoneCapabilities.ts`, mobile board i18n |

## Verification plan (red first)
- Store (`cargo test -p goat2-board`): the person resolve creates the owner receipt and survives a reopen from a
  snapshot and from a journal tail. It refuses `read`, non-attention events and person-authored events, and it is
  idempotent. A person read returns `resolvedReceipts`, and a thread read omits them.
- Host (`cargo test -p goat2-host --test board_ws --test remote_board`, `-p goat2-host-ws --lib board`): a WS person
  resolve pushes a `receipt` update to a second watcher, and a fresh read carries it. A person resolve relayed to a
  remote board is recorded on the owning machine.
- Web (vitest): stale classification and `eventIds`, read rehydration, the resolve flow, failure handling and the
  departed-author label. AttentionStrip shows no Quick steer for departed authors and offers Clear all for stale.
- Mobile (vitest): the presentation helper, attention Resolve and Clear all, and snapshot receipts and former members.
- Gates: `cargo clippy --all-targets --locked -- -D warnings` on the changed crates, `cargo fmt --all -- --check`,
  `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm check:parity`,
  `pnpm --filter @goat2/web check:entry-bundle`, oxlint, `scripts/check-discipline.ts`, `git diff --check`, plus
  before/after web captures.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/d8f31245` | local lead | full vertical fix | base `e7fea6aa2c8`, tip see PR (2026-12-18) |

## Verification Proofs
All proofs are on branch `goat/d8f31245`. Each check names the commit it ran on.

- Red first, store: `cargo test -p goat2-board --test store_person_resolve` on the contract-only change failed 4/4
  (`Forbidden("only a member thread acknowledges")`, empty `resolvedReceipts`). After the fix, `cargo test -p
  goat2-board` passed every suite (5/5 person-resolve tests, including restart, snapshot and no answer target after
  reopen).
- Red first, projector: `the_persons_posts_never_ask_and_done_or_decision_replies_settle_like_the_web` failed on the
  old `scope.rs` (`left: 3`). After the fix, `cargo test -p goat2-client-core --test board_projection` passed 25/25.
- Host: `cargo test -p goat2-host --test board_ws` passed 8/8. It covers a WS person resolve, `read` refused, a
  live `receipt` pushed to another watcher, a reload carrying `resolvedReceipts`, and operate scope. `--test
  remote_board` passed 11/11; a person resolve relayed to the owning machine is recorded there and pushed back.
- Web: `vitest run src/board src/features/board src/host/fakeHost.boards.test.ts src/host/c52c.test.ts` passed 83/83.
  `--project browser src/board/BoardNeedsYou.browser.test.tsx` passed 2/2 and failed on the base web files
  (`expected … length of 1 but got 3`). The before and after captures come from that test.
- Mobile: `vitest run src/features/board/ src/connection/board-core.test.ts scripts/sync-board-i18n.test.ts` passed
  71/71. `node scripts/sync-board-i18n.mts --check` reported no changes.
- Gates: workspace `cargo clippy --all-targets --locked -- -D warnings` reported 0 errors and 0 warnings, and
  `cargo fmt --all -- --check` passed. The other gates all passed: `pnpm -r typecheck`, `pnpm check:i18n` (11,622
  keys, 0 problems), `pnpm check:ratchets` (after dropping a native `title` tooltip it caught), `pnpm check:parity`
  (0 findings), `pnpm --filter @goat2/web check:entry-bundle`, `pnpm lint:oxlint`, `node scripts/check-discipline.ts
  origin/goat2 HEAD` (0 findings) and `git diff --check`.
- NOT RUN: iOS Simulator Release Hermes QA (the coordinator runs it after the PR opens), Kotlin compile of the native
  bridge (unchanged), full `lane=full` CI.
- After the code review fixes: `cargo test -p goat2-board -p goat2-host-peer -p goat2-host-ws` passed 17/17
  binaries. `cargo test -p goat2-host` passed for `board_ws` 9/9 (with the event-before-receipt ordering test),
  `remote_board` 11/11, `board_mcp`, `board_actor_wake`, `board_bot_collab` and `admission`. Web board,
  fake-host and c52c suites passed 86/86.
- Pre-existing, not from this branch: `board_mesh_hub::lost_answers_and_restarts_wake_each_waiter_exactly_once`
  fails on this Mac with `Locked` at `crates/goat2-host/tests/board_mesh_hub.rs:83` (the restarted host cannot
  reopen its store within 10 s). It fails the same way with `crates/` checked out at base `e7fea6aa2c8` (3 of 3
  runs). The other 11 `board_mesh_hub` tests pass, Hub moves included.

## Open Gaps
1. Mobile iOS Simulator Release Hermes QA with the paired GOAT Dev host (the coordinator runs it on the Draft PR).
2. Opt-in CI labels and merge belong to the coordinator (this lane opens a Draft PR only).
3. P2, fix forward: Hub archive and transfer after a compaction replays journal lines only, so retained receipts
   (member and person) live only in the snapshot. The next step is a compact-then-transfer regression in
   `crates/goat2-host-bot` archive tests, and carrying receipts of retained events into the rewritten journal.
4. P2, fix forward: mobile channel rows other than All and `#main` still take their attention count from the
   projector, which includes stale items.
5. P2, fix forward: mobile outcome status (`needs_you`) from the projector also counts stale items, and a member
   that rejoins replaces its former membership row by thread key, so the old member id loses its name on mobile.
