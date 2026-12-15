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

## Status
In progress.
