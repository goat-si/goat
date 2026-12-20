# Addressed board updates during child turns

## Plan and audit

Base `1da2dea4c8b4973d8a8aaa6f7814dc984bb7a125` includes #6149
(`0b6aca771e9`) and #6240 (`c664496e1c9`). No board.post or board.wake
implementation was found in GOAT 1 server sources on origin/dev.

- Reproduce the queue on a busy fake engine in `crates/goat2-host/tests/board_actor_wake.rs`
  and between two test hosts in `crates/goat2-host/tests/board_mesh_hub.rs`.
- Classify direct owner instructions and answers for live and recovered deliveries in
  `crates/goat2-board`. Preserve board-only owner policy, broadcast, mute and receipt rules.
- Keep peer authorization, expiry, generation checks, receipt keys and id-only notices.
  Route remote deliveries through the board actor in `crates/goat2-host-core`.
  Reuse automatic hold, steer retry, one queued row per board and idle admission.
- Check ordinary updates, replay, busy, idle, unsupported engines and urgent delivery.
  Run targeted Rust suites and formatting. No GUI, production hosts, CI or review dispatch.

## Red before changing production code

- `cargo test --locked -p goat2-host --test board_actor_wake --test board_mesh_hub --no-fail-fast directed_owner`
  exited 101. Local direct and queued promotion saw zero steers instead of one.
  The remote generic wake already steered direct posts, but a routine delivery
  left zero queued rows instead of one. Idle admission passed.
- `cargo test --locked -p goat2-board --test store_wakes directed_owner` exited 101.
  The first direct owner delivery lacked priority.

## Delivery decision

Observed at `d2c601825a2480d27df8a3ebb692b45baf259326` (regression tests)
and fixed at `1fb6a348859ff30139c9dfdfbdce732538330f60` on
`goat2_board_child_steer_f034`.

- `crates/goat2-board/src/state.rs:186` indexes nonbroadcast, explicitly
  addressed instructions and answers from the authenticated owner. The new
  snapshot bit defaults to false when absent. At `crates/goat2-board/src/store/ops.rs:405`
  this affects only already queued non-owner recipients, both live (435)
  and pending (537). The event urgency and emergency recipient rules stay intact.
- `crates/goat2-host-bot/src/bot/auto_hub/board_wake.rs:341` already sends
  delivery priority in the existing peer urgent bit. After launch, expiry,
  id, receipt and generation checks, `crates/goat2-host-core/src/mcp/remote_dispatch/board_rpc.rs:48`
  uses the common id-only delivery notice and board actor. Remote waiter
  notices retain their own path. No new wire fields or raw event text.
- `crates/goat2-host-core/src/core/actor/board_wake.rs:152` marks both sources
  as automatic server inputs. Existing coalescing promotes a pending row,
  and the steer gate (165) keeps Stop, open requests, usage limits, unsupported
  providers and declined steers on the durable path.
- Compatibility risk inferred from the code. Older senders and snapshots
  without the classification can leave regular updates queued on a newer
  receiver. Older receivers retain their generic wake behavior and may show
  the delivery priority as urgent. No queued inputs are retroactively rewritten.

## Verification on the implementation

Test hosts used fake engines, disposable data homes, private HOME and Pen SSH
directories. The peer tests use test connections only.

- `cargo test --locked -p goat2-board --no-fail-fast` passed 87, including
  `crates/goat2-board/tests/store_wakes.rs:242` for recovery and negative cases.
- Repeated the focused host command above. All five passed, including
  `crates/goat2-host/tests/board_actor_wake.rs:1370` and
  `crates/goat2-host/tests/board_mesh_hub.rs:488` and 573.
- `cargo test --locked -p goat2-host --test board_mcp --test board_bot_collab --no-fail-fast`
  passed 13 MCP and 11 bot tests.
- `cargo clippy --locked -p goat2-board -p goat2-host-core -p goat2-host --lib --test board_actor_wake --test board_mesh_hub --test store_wakes -- -D warnings`,
  `cargo fmt --all --check`, `pnpm check:ratchets`, `git diff --check origin/goat2...HEAD`
  and `node scripts/check-discipline.ts origin/goat2 HEAD` exited 0.
- `cargo test --locked -p goat2-host --test board_actor_wake --test board_mesh_hub --no-fail-fast`
  passed all 31 actor and 14 mesh cases, including the online Hub transfer,
  old-peer, unbound, revoked, stale generation and replay tests. Total across
  the five suites was 156 passed, zero failed or ignored.
- NOT RUN: workspace-wide gates, independent review, live production or GUI
  checks and CI. The assignment was limited to targeted tests on this branch.
