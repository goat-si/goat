# host-core line ratchet headroom

- Date: 2026-12-24. Base: `e3bc64ff81`, where `host-core-src-lines` was 88,049 / 88,000 and failed on every PR.
- Rule: `scripts/lib/ratchet-part-hot-w4.ts` leaves out test files and `cfg(test)` items, so moving tests lowers nothing.

## Moved, no behavior change

| From `crates/goat2-host-core/src` | To | Kept in core |
|---|---|---|
| `worktree/wiring.rs`: saved launches, preparation request and events | `crates/goat2-host-worktree/src/worktree/stored_launch.rs` | re-exports, and a `request` wrapper that passes `HostOptions::data_dir` |
| `core/mcp_terminal.rs`: signed handles, ownership checks, error mapping, output cap | `crates/goat2-host-ports/src/core/terminal_handles.rs` | the handlers, the grants and the signing secret |
| `core/inbox_feed.rs`: which lines and card updates change the inbox | `crates/goat2-host-ports/src/core/inbox_changes.rs` | the feed task and its state |
| `bot/hooks/pool_brain.rs`: `deadline_refusal` | `crates/goat2-host-ports/src/bot/brain_fence.rs` | re-export |

Result: 87,348 lines. The ceiling stays at 88,000. `hmac` left core's dependencies with its only user.
