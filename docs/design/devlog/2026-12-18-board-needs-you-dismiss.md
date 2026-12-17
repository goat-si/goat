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
| `goat/d8f31245` | local lead | full vertical fix | base `e7fea6aa2c8` (2026-12-18) |

## Verification Proofs
NOT RUN: everything (plan stage).

## Open Gaps
1. Plan review (gpt-6.3-astra, high).
2. Implementation, gates, independent code review, Draft PR.
3. Mobile iOS Simulator QA (the coordinator runs it after the PR opens).
