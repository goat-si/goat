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
