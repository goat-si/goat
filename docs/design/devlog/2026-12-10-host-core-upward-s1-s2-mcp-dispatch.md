# Host-core upward split, slices S1 and S2: goat2-host-mcp-dispatch

## Goal

Move the MCP effects (`impl McpHost` in `core::mcp_ops` and the host halves of the split MCP dispatch files) out of
`goat2-host-core` into a new layer-7 crate, `goat2-host-mcp-dispatch`, as
[the ADR](../adr-host-core-upward-mcp-bot-split.md) slices S1 (shared helpers moved into core) and S2 (the crate)
describe, with no behaviour change, no crate cycle and `host-core-src-lines` measurably lower.

## Baseline & Audit Evidence

- Started from `origin/goat2` `e181d82dbc` (the ADR merge, #5101); merged `origin/goat2` `f847896944` once
  (no conflicts; git followed the renames of `core/mcp_ops.rs` and the launch recovery tests).
- `host-core-src-lines` (the ratchet's own measure, observed): 151,989 on `f847896944`, 128,926 on this branch
  (-23,063, -15.2%). The ADR estimated about 126.0k after S2; the difference is the shared helpers S1 had to keep
  in core (below) and `mcp/schedule.rs`.
- `backrefs <MCP cluster>` (observed, probe on the S1/S2-prep commit, cluster without `mcp/schedule`): 1 line,
  `core/host_options.rs` installing the in-place surface that the move commit replaces.
- The privacy probe cannot see calls of trait methods: host-core called `McpHost` methods on `Host` in
  `remote_surface.rs` (peer thread reads), `task_create.rs` (`thread_start`), `remote_list.rs` (`thread_list`),
  `peer_thread_ops.rs` (`thread_read`), `remote_control.rs`, `remote_read.rs`, `remote_queue.rs` (`is_plan_mode`)
  and the Remote MCP tunnel start and settings route (`Arc::new(self.clone())` as `Arc<dyn McpHost>`). The compiler
  found them once the impl moved.

## Decisions

- **One hook, returning the surface.** `core/peer_tools.rs`: `PeerToolSurface::tools(&self, &Host) -> Arc<dyn McpHost>`,
  installed through `HostOptions::peer_tools` (`with_peer_tools`); the facade installs `McpDispatch` in
  `server.rs`. The ADR's `handle(path, args)` shape could not serve the trait-method back-calls above.
  `Host::mcp_tools()` refuses with `unavailable` when no surface is installed. The slot is in `Inner.opts`
  (no new `Inner` field).
- **Local calls carry their surface.** `remote_dispatch::task_create` and `thread_list_everywhere` take the
  `&dyn McpHost` the call came in on, so a local `task.create` or `thread.list {allHosts}` never depends on the
  slot; only peer-originated calls and the tunnel use `mcp_tools()`.
- **Orphan rule:** `pub struct McpSurface(pub Host)` (`#[repr(transparent)]`, `RefCast`, `Deref<Target = Host>`)
  carries `impl McpHost` and the former `impl Host` blocks of `core/mcp_ops*`.
- **Moved files keep their paths.** The new crate's root names host-core's modules and its `core` and `mcp`
  modules re-export host-core's before adding the moved ones, so the 87 moved files keep `crate::...` paths and
  `git diff -M` shows them as renames.
- **S1 kept more in core than ADR §5.3 listed:** the closure of the shared helpers (`core/peer_exec.rs`,
  `core/schedule_writes.rs`, `core/thread_list.rs`, `core/queue_ops.rs`, `core/tool_access.rs`,
  `core/commands/worktree_handoff.rs`, `core/commands/artifact_ui.rs`); `mcp/schedule.rs` stays (the scheduler
  status fan-out is a peer's schedule read).
- **Inner reads** in the moved code use accessors (`mcp_state()`, `bot_state()`, `screen_state()`,
  `forge_state()`, `secrets_state()`, `mesh_state()`, `files_state()`, `global_skills()`, `stall_recorder()`,
  `child_registrations()`, plus test-support `runtime_table()`, `sessions_table()`, `starting_table()`,
  `child_reservations_table()`, `card_sender()`, `waiters()`); `host-core-inner-pub-fields` stays 0.
- **Tests:** the host-core test files that call `McpHost` on a whole `Host` moved to the new crate (about 30
  files, whole or the affected tests); the test hooks they arm in host-core moved from `cfg(test)` to
  `cfg(any(test, feature = "test-support"))`. `make_host` and friends moved to `core/test_hosts.rs`.
- **Layers:** dispatch 7, facade 6 -> 8, parity 7 -> 9 (layer 6 is left for `goat2-host-bot`, slice S4).
- **Not done here (S3/S4 prep):** the bot-side items of ADR §6.5 and the `BotState` field moves; S2 does not need them.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_waveb-s1-hostcore-mcp-dispatch` | Wave B lane (cc-02) | ADR slices S1 + S2 | see the PR (2026-12-10) |

## Verification Proofs

On the branch tip (Linux):

- `cargo test --locked -p goat2-host-core --lib`: 933 passed, 0 failed, 2 ignored.
- `cargo test --locked -p goat2-host-mcp-dispatch`: 519 passed, 0 failed, 1 ignored; integration test 1 passed.
- `cargo test --locked -p goat2-host-mcp --lib`: 241 passed.
- `cargo test --locked -p goat2-host --lib`: 108 passed.
- `cargo clippy --locked -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host-mcp -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`: clean.
- `cargo fmt --all --check`, `python3 scripts/check-layers.py --manifests` (51 crates, 0 violations),
  `pnpm check:ratchets` (host-core-src-lines 128,926 / 152,090; goat2-host-src-lines 14,354 / 14,355),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).

NOT RUN: `cargo test -p goat2-host --tests` (the facade's integration tests), the full workspace test suite, macOS
and Windows builds, the probe's `needs` section on the prep commit (visibility was widened in the move commit, where
the compiler named each item).

## Open Gaps

1. The desk lowers `host-core-src-lines` to 128,926 after merge (`node scripts/check-ratchets.ts --lower`).
2. About 790 host-core items went from `pub(crate)` to `pub` for the new crate; S3/S4 can narrow the ones
   only the moved tests use behind `test-support`.
3. Slices S3 and S4 (bot hooks and `goat2-host-bot`), with the bot-side S1 items.
