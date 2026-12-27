# host-core line ratchet headroom, second pass

- Date: 2026-12-26. Base: `899340978f`, where `host-core-src-lines` was 88,070 / 88,000 and failed on every PR.
- Same rule and pattern as [the 2026-12-24 pass](./2026-12-24-host-core-ratchet-headroom.md): only code that names no `Host`
  moves down to `goat2-host-ports`, and core re-exports it at its old path.

## Moved, no behavior change

| From `crates/goat2-host-core/src/core` | To `crates/goat2-host-ports/src` | Kept in core |
|---|---|---|
| `mod.rs`: `StartStopCause`, `StartInterruptFence`, `StartInterruptGuard`, `StartGate`, `GateState` | `core/start_stop.rs` | `PendingStart`, `StopRequest`, the runtime that holds them |
| `mod.rs`: `StreamingText` and its counters | `core/streaming_text.rs` | `LiveThread` and the host-wide tail bound |
| `mod.rs`: `disk_rank` | `core/disk_reader.rs` | the pressure monitor |
| `actor/support.rs`: resend holds, native subagent limit, scratch folder | `core/engine_start.rs` | `cut_off_item`, the wakes |
| `memory_withdraw.rs`: `MemoryWithdrawals` | `core/memory_withdrawals.rs` | the messages to the sessions |
| `pr_sync.rs`: card rules, `SeenCard`, `Parts`, `BackoffState` | `core/pr_sync_cards.rs` | the sweeps and the reactor loop |
| `commands/artifact_ui.rs`: store refusals, write results, file kinds | `mcp/artifact_answers.rs` | the commands |

`FilesState` was a candidate and stayed: it holds the secret that signs terminal handles, and its accessor is private to core.

Result: 87,377 lines. The ceiling stays at 88,000.
