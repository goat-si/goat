# Board C07b-Mobile-UI: the thread Board on GOAT 2 Mobile

## Goal
Show a thread's board on the phone (Goal, Outcomes, Needs you, Activity with `#seq`, Quick steer, Manage live work,
handoff from GOAT Bot Home) with every board projection computed in Rust (C07a `BoardProjectorHandle`), over the
`board_ws/1` frames of C02-WS, in 9 locales, with a seeded paired E2E (`--open-thread board`).
Base: `origin/goat2_board_w2_c02_ws` (#6097) at `679fe30d96`, which carries #6087 (C07a) and #6088 (W0).

## Baseline and audit evidence
- The phone reaches the host through `packages/client-runtime/src/goat2/wire.ts` and `goat2.*` session methods
  (`session.ts` `goat2Methods`), not through `HostClient`. Observed: the wire dropped `board_update` frames (they carry
  `boardId`, no `subId`/`reqId`) and `command()` always adds a top-level `clientRequestId`, which the closed
  `subscribe_board`/`unsubscribe_board` deserializers refuse (`crates/goat2-contracts/src/subscribe/client_frame_board.rs`).
- Observed: `BoardProjector::drain(scope, 0)` always answers a full, sorted patch
  (`crates/goat2-client-core/src/projection/board/patch.rs` `drain`: `from_revision == 0` is full).
- Observed: a person's WS post may use any member-postable kind (`crates/goat2-board/src/validate.rs`), and person
  `ask`/`blocked` events count as attention in the projector (`scope.rs` `attention_kind`).
- Observed: no Cycle 06 (desktop/web) board UI exists in the repo yet; the 31 strings' meaning is defined here.
- Ratchets that bound the shape: `client-runtime-nonshim-prod-files` (no new production file in client-runtime),
  `mobile-file-lines-over-1000`, diff-0 files `reducer.rs`, `ThreadRouteScreen.tsx`, `GoatBotScreen.tsx`;
  `MobileBotWork.tsx` 994 -> <= 961 lines.

## Decisions
- **Zero JS board reducer.** The phone passes the host's board JSON as it arrived to native (`attachBoard` with a
  snapshot `{read, members, plan, summary}`, `applyBoard` with each `board_update`) and after every applied change
  calls `drainBoard(scope, 0)`; Rust answers a full, sorted patch the UI renders as-is (no merge, sort, unread or
  attention logic in JS). Incremental patches (`drain(from)`) are a later optimisation for large boards.
- **Typed native results.** Every native board call answers `{ok: true, value}` or `{ok: false, rejection: {code,
  message}}`; `board-core.ts` validates shapes strictly. A build without the five native functions keeps the Board
  off (`status: "off"`); there is no JS fallback.
- **Scope.** `{accountGeneration: 0, environmentId, machineId: "local", boardId: "brd_<threadId>", epoch}`; boards of
  remote (`goat2-remote:`) threads stay off (C02 open gap 3: frames carry no `machine`).
- **Wire.** `board_update` routes to per-board watchers; `subscribe_board`/`unsubscribe_board` go without
  `clientRequestId`; `board_action` keeps it. Methods `goat2.subscribeBoard` and `goat2.boardAction` live in
  `session.ts` (no new client-runtime file).
- **String semantics** (the 31 Cycle 06 literals): Hold/Resume pause sending of the Quick steer draft and keep it
  (`Sending is on hold. Your draft is saved.`); Manage live work lists active member threads with Open thread, Stop
  (interrupt) and Force stop; Join board enrols a worker thread on the GOAT Bot conversation's board through
  `join_thread` from the Bot Home handoff pane (`Handoff details`).

- **Shared board controller.** One subscription, one native scope and one state per (environment, board) at module
  level, reference counted across mounts (the same thread can be on the navigation stack twice); the wire counts
  watchers per board and sends `unsubscribe_board` only when the last one leaves (the host keeps one watch per board
  per connection).
- **Header placement.** On iOS glass the pill overlays directly under the navigation header and its 44pt reaches the
  feed's top inset through `ThreadTopAccessoryInsetContext` (one expression in `ThreadDetailScreen.tsx`); where the
  header is in flow the pill is in flow. `ThreadDetailScreen` keeps its identity (always-present slot and provider).
- **i18n.** `New` (the unread divider) uses `$context: "boardDivider"`: the bare `New` key already means
  "create new" in the app (ko "새로 만들기"). Existing translations of shared strings are kept.
- **Bot Home handoff.** The Board action on a task with a worker opens `MobileBoardHandoff` inside the Home modal (no
  stacked modal): the GOAT Bot conversation's board, and Join board enrols the worker there with `join_thread`.

## Review
- Round 1 (independent, gpt-6.1-terra high, on `86273fbfd3`): BLOCK. P1-1 two streams or mounts of one board: the
  first to end unsubscribed and detached the shared native scope, silencing the other; P1-2 Add outcome was offered
  without `canOperateThread`; P2-3 errors hid the board with no retry. Fixed red-first in `8c4bf7f022`,
  `b245047d6e`, `73bcfa2811` (each test failed before its fix: Add outcome present; 2 subscriptions instead of 1;
  wire `{before:1,after:2}` vs `{before:0,after:1}`; Try again absent).
- Round 2 (on `be9b33255e`, after merging `origin/goat2`): PASS, no P0/P1. P2 follow-ups below.
- GOAT 1 (`916b5ccc1b2`) has no thread board; nothing to lift.

## Verification proofs
On the final head (after merging `origin/goat2`):
- `pnpm --filter @goat/mobile test` (whole suite) -> 1148 files, 11059 passed, 1 skipped, 0 failed (incl. the 320pt pill,
  62% sheet, 85% wide sheet, 699/700 split, `board-core` typed bridge, `useMobileBoard`, `MobileBotWork`/`MobileBotTaskList`,
  `catalogs.test.ts`, `freezeGuard`, `reactCompilerCoverage`).
- `pnpm --filter @goat2/client-runtime test` -> 417 files, 4974 passed (incl. `boardMethods.test.ts`).
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `node scripts/check-ratchets.ts`, `pnpm check:i18n`,
  `node scripts/check-surface-parity.ts` (0 findings), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) -> exit 0.
- `apps/mobile/scripts/sync-board-i18n.mts --check` -> no changes; `node --test scripts/mobile-paired-e2e.test.ts` -> 31 passed.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check` -> deterministic, 28 board projector exports,
  Swift 6 smoke against the real FFI passed.
- `node scripts/mobile-paired-e2e.ts --platform none --open-thread board --host-bin target/debug/goat2-host` (worktree host)
  -> boardProof: goal, outcomes o1-o3, progress/done/blocked/ask at #4-#7, 3 active members.
- Line counts: `MobileBotWork.tsx` 961; diff-0 files unchanged (`reducer.rs` 1172, `ThreadRouteScreen.tsx` 1375,
  `GoatBotScreen.tsx` 1390).
- NOT RUN: Release Hermes iOS simulator proof on this Mac (Rust targets aarch64-apple-ios/-sim not installed; toolchains
  are owner-only): handed to the coordinator, who runs it on the final head.
- NOT RUN: Kotlin compile of `GoatBoardBridge.kt` (no kotlinc here; Android builds run on lidge); read against the
  generated bindings only.

## Open gaps (fix forward)
1. P2: a board whose first subscribe fails before it was ever ready shows no retry (`MobileBoardHost.tsx` only offers
   Try again for a known board).
2. P2: two `goat2.subscribeBoard` handshakes for one board in flight at once on one wire: the host cancels the first
   request (`crates/goat2-host-ws/src/ws/board.rs`); the shared mobile controller makes this unlikely, the wire should
   still serialize the handshake.
3. Every applied update drains a full patch (`drainBoard(scope, 0)`) on the JS thread; incremental drains (or the
   module's own queue) are the follow-up for large boards (recorded in `freezeGuard.test.ts`).
4. Long-press shows the full text in place; a separate clipped 3-line preview is not implemented.
