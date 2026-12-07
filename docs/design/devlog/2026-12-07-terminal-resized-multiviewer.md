# Terminal grid changes reach every viewer (075 P1-5, `terminal_resized`)

## Goal
When two viewers show the same terminal and one resizes it (or another client of the terminal core
does), every other viewer learns the grid the program now has, so its renderer stops drawing at a
stale size. A client that reconnects learns the current grid at once.

## Baseline & Audit Evidence
Baseline `goat2` at `4351cfd5463` (2026-12-07). Observed by reading code at that commit:

- `crates/goat2-host-terminal/src/terminal/service.rs` attaches with `resize_notifications: true` and
  turns the core's RESIZE stream frames into `TerminalEvent::Resized`, but
  `crates/goat2-host-ports/src/terminal/ws.rs` dropped that event in its stream loop.
- All host-side viewers of one terminal share one core attach, so a resize sent by viewer A through
  `TerminalService::resize` never came back as a core notification for viewer B: the host had to
  announce its own resizes.
- `crates/goat2-host-ws/src/ws/remote_panel/stream.rs` relays a remote terminal stream and fails it
  (`remote_unreachable`) on any frame type outside its allow-list, so an older relaying host would
  break if a newer remote host sent a new frame type unasked.
- v1 lifted contracts already carry shared PTY grid changes on the terminal `activity` event
  (`packages/v1/contracts/src/terminal.ts`, TerminalActivityEvent), and the ghostty surface draws at
  most that grid (`apps/web/src/v1/terminal/ghostty/surface.ts`, setSharedGrid).

## Decisions
- Additive `HostFrame::TerminalResized { subId, terminalId, cols, rows }`, sent only when the
  subscription opts in with `subscribe_terminal.resizeNotifications: true`. Older hosts ignore the
  field (ClientFrame has no deny_unknown_fields); older clients and relays never receive the frame.
  The opt-in was confirmed by the Terra P/A audit.
- The grid counts as changed only after the resize frame was written to the core (writer commit),
  and the size change and its event happen under the attach's state lock. A subscription takes its
  starting size under the same lock as its event receiver, so the size it reports and the events
  after it never disagree. A grid equal to the current one announces nothing.
- Each subscription is told the current grid once per attach it follows (after the replay up to
  the subscription), and again after it lagged, because a resize may have been among the missed
  events.
- Terra C review round 1 (P1): output that came after a resize must reach the client after the
  resize frame. Each `TerminalEvent::Resized` carries a `GridChange` with a per-attach `seq` and
  the buffer position where it took effect, and output events carry their epoch. The stream sends
  output only up to the position of the event it handles, then the resize. Resizes with a `seq`
  already sent (stale after a lag) are skipped (round 1 P2).
- Terra C review round 1 (P1): a resize is skipped only when it is the last grid asked for and
  either still queued or what the core has. The count of queued writes is released by a drop guard
  on the commit closure, so a frame dropped unwritten (deadline guard, closed connection) does not
  block later resizes. A core notification does not change what this host asked for. Guarded
  resizes keep the old rule (skip only when the core already has the grid).
- Clients map the frame to the v1 `activity` event with `cols`/`rows` (web seam and
  client-runtime). The view does not send a resize back because of it.
- Sizing policy stays last-writer-wins, the GOAT 2 behaviour before this change. v1 used the smallest
- Terra C review round 3 (P1, superseding the queued-write rule below): `AttachedState.queued`
  holds one entry per queued resize write, in the writer's order (registration and enqueue
  happen under a per-attach async lock). Each entry leaves when its frame is written or dropped,
  including a caller cancelled while waiting for room. A repeat is skipped only when nothing is
  queued and the core has the grid, or the newest remaining write is this grid and cannot be
  dropped (no guard, not inside a brain-deadline call).
- Terra C review round 4: APPROVE, no P0/P1.
- Terra C review round 2 (P1, superseding the round 1 items above where they differ): `Cleared`
  carries the new epoch's cursor, and the stream sends only the reset for it, so a clear, a resize
  and new output queued behind a slow client arrive in that order. A bounded read that lands in an
  epoch other than its target's sends nothing (those bytes follow with later events). Guarded and
  unguarded writes are both counted while queued, and a request is skipped only when nothing is
  queued and the core has the grid, or when the last queued write is unguarded with this grid. A
  guarded write can be dropped silently, so it never settles a later request.
  grid of all viewers per axis (Terra audit, P2). Changing the policy is left as an open gap.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r2_l3_terminal_resize_herdr` | R2-L3 | contracts, host terminal, ws relay, web + client-runtime | see PR (2026-12-07) |

## Verification Proofs
- Red before the fix: `cargo test -p goat2-host-ports --lib terminal::ws::tests::a_resize` -> 2 failed
  (viewer B never got a `terminal_resized` frame).
- Green after: `cargo test -p goat2-host-ports --lib terminal::ws` -> 9 passed;
  `cargo test -p goat2-host-terminal --lib terminal::` -> 57 passed, 1 ignored.
- Round 1 fixes: `output_after_a_resize_follows_the_resize_frame_for_a_slow_viewer` failed with
  the previous unbounded drain (AFTER reached the client before the 132x50 frame) and passes with
  the bounded drain. `cargo test -p goat2-host-terminal -p goat2-host-ports` -> 57 + 98 passed.
  The service test now also covers another core client changing the grid and the earlier grid
  being written again.
- Round 3 fixes: unit test `a_dropped_write_leaves_the_newest_remaining_write_in_charge`.
  `cargo test -p goat2-host-terminal -p goat2-host-ports` -> 59 (+1 ignored) + 99 passed on
  `1cfe3f154b9`; `cargo check --tests` for goat2-host-core, goat2-host-ws, goat2-host and
  goat2-parity clean.
- NOT RUN: an integration test that stalls the hc writer and cancels a resize mid-send (the fake
  core has no hook for it); full `goat2-host-ws` / `goat2-host` suites (compiled only); a manual
  two-window check in the packaged app.
- `cargo test -p goat2-contracts --test roundtrip` fails `canonical_and_derived_round_trip_and_validate`
- Round 2 fixes: `a_clear_then_a_resize_keep_their_order_for_a_slow_viewer` failed with the old
  unbounded drain on `Cleared` (order `reset, AFTER`) and passes now; the service unit test
  `only_a_queued_unguarded_write_settles_a_repeat` covers mixed guarded/unguarded queues.
  `cargo test -p goat2-host-terminal -p goat2-host-ports` -> 58 (+1 ignored) + 99 passed.
  (256 vs 258 roots) on `origin/goat2` `91f148c7bcc` without this change too; not caused here.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` regenerated
  `packages/contracts-rs`; fixtures `host_frame/terminal_resized.json` and
  `client_frame/subscribe_terminal_resize_notifications.json` added.
- Web: `vitest run --project unit` on the terminal seam, host client and fake terminal tests -> 60 passed.
  client-runtime: `vp test run` on terminalMethods and wire tests -> 31 passed.

## Open Gaps
- P2: sizing policy. v1 sized the PTY to the smallest viewer per axis and recomputed when a viewer
  left; GOAT 2 keeps last-writer-wins. Next step: track each subscription's requested grid in the
  terminal service and resize to the per-axis minimum, with a test for a viewer leaving.
- P2 (Terra round 4): after a broadcast lag the stream sends the buffered output, then the latest
  grid, so resize boundaries lost in the lag are not replayed and wrapping can briefly differ.
  Next step: on lag, send a reset/resync (replay from the buffer under the current grid).
