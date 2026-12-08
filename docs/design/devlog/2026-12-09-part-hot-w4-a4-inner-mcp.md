# PART HOT W4 lane A4: `Inner.mcp` sub-struct

## Goal
Lane A4 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 13 MCP fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `McpState` owned by `core/host_mcp.rs`, with its 5 locks private
to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `fa133d2fea` (A3 #4660 landed). `PART_HOT_W4_measure.py inner`: 120 fields, 50 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved: `mcp_url tokens remote_mcp code_mode_probes turn_code_task_counts reply_inbox reply_inbox_clock
  external_mailboxes cell_recovery mcp_servers mcp_telemetry keys keys_refusal` (the script's MCP tag), declared in their
  old relative order. Its locks are `tokens`, `turn_code_task_counts`, `reply_inbox`, `keys` and `keys_refusal`; none
  appeared in a `locks` pair before this slice.
- `McpState` and `Inner.mcp` are `pub(crate)`: `external_mailboxes` and `mcp_servers` are read from `mcp` and `channels`
  tests, so those two accessors are `pub(crate)`; the other accessors and methods are `pub(super)`.
- Locks: `Host::keys` and `report_keys_refusal` moved verbatim from `core/host_threads.rs` (only the field path
  changed), so `keys` is still held while `keys_refusal` is taken. The other sites call one method each that takes and
  drops the lock as the inline code did: `register_grant`, `revoke_grants`, `grant` (the constant-time scan, moved
  verbatim), `turn_code_task_count`, `end_turn_code_tasks` and `with_reply_inbox(f)`, which runs the old guarded
  expression (including the `match` in the reply watch task, and `inbox_now()` as an argument of `watch`) inside the
  same guard with the same poison handling. In `issue_token` the `McpGrant` is now built before the `tokens` lock is
  taken; it reads only locals and `opts`, never that lock.
- `McpState::new(remote_mcp, external_mailboxes, mcp_servers)` builds the other ten values with the old expressions; the
  `RemoteMcpController` expression stays inline as its first argument. It runs at the old `tokens` slot, so the reply
  inbox epoch and clock start a few statements earlier in `Host::open`; nothing reads them before `Inner` exists.
- Drop order: `mcp` sits where `tokens` was. None of the 13 has a `Drop` that reaches another `Inner` field (the remote
  MCP tunnel is stopped explicitly in `host_lifecycle.rs` at shutdown).
- `core/keys_status_tests.rs` (Windows only) is mounted from `host_mcp.rs` with `#[path]` (file not moved) so it can
  still close the private `keys` cache; it was compiled here once with `cfg(test)` to check it, then put back.
- `docs/lanes/PART_HOT_W4_measure.py`: the `mcp` handle is added to the MCP tag. `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a4_inner_mcp` | PART_HOT W4 lane A4 | McpState sub-struct | see PR |

## Verification Proofs
Observed on the code commit `9ed323b7db`:
- `PART_HOT_W4_measure.py inner`: 108 fields (120 - 13 + 1), 45 Mutex/RwLock (50 - 5), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: 23 pairs, 15 cross-domain; the sorted pair set is identical to base once the `e.g.`
  file is stripped. "fns taking an Inner lock" 127 -> 123: the moved functions took MCP locks, which are no longer
  `Inner` fields.
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1476 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`:
  109 passed, 0 failed.
- `pnpm check:ratchets` exit 0 (`host-core-inner-fields` 108 / 143, `host-core-inner-locks` 45 / 54, LOWERABLE, not lowered);
  `node scripts/check-discipline.ts fa133d2fea HEAD` 0 findings (against the newer `origin/goat2` tip the two-dot diff
  picks up #4661's moved `code_join_tests.rs`; the branch merges into that tip without conflicts).
- Review: Grok 4.7 (read-only, one round) APPROVE, no findings.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds and the Windows-only `keys_status_tests` run (platform-neutral moves).
