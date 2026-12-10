# Host-core upward split, slices S1 and S2: goat2-host-mcp-dispatch

## Goal

Move the MCP effects (`impl McpHost` in `core::mcp_ops` and the host halves of the split MCP dispatch files) out of
`goat2-host-core` into a new layer-7 crate, `goat2-host-mcp-dispatch`, as
[the ADR](../adr-host-core-upward-mcp-bot-split.md) slices S1 (shared helpers moved into core) and S2 (the crate)
describe, with no behaviour change, no crate cycle and `host-core-src-lines` measurably lower.

## Baseline & Audit Evidence

- Started from `origin/goat2` `e181d82dbc` (the ADR merge, #5101); merged `origin/goat2` `f847896944` once
  (no conflicts; git followed the renames of `core/mcp_ops.rs` and the launch recovery tests), then `eee3d18994`
  once: four conflicts, all carried into the moved files (`Cargo.lock`; `providers_worktrees.rs` now calls
  #5147's `providers::mcp_list::build_mcp_provider_list` through `provider_registry()`; `mcp_ops.rs` imports and
  #5143's `asset_service` / `media_caller_context` on `McpSurface`; #5147's fixture changes in `core/test_hosts.rs`).
  Two new #5147 calls in the facade's `tests/mcp_provider.rs` go through `host.mcp()`.
- `host-core-src-lines` (the ratchet's own measure, observed): 151,999 on `origin/goat2` `a7b3653fe4`, 129,115 on
  this branch (-22,884, -15.1%). The ADR estimated about 126.0k after S2; the difference is the shared helpers S1
  had to keep in core (below) and `mcp/schedule.rs`.
- Probe `backrefs <MCP cluster>` (observed; cluster = the ADR's minus `mcp/schedule`, which stays):
  - S1 commit `8a2151397f` (run with `mcp/schedule` in the set): 6 lines; the 2 `remote_surface.rs` calls into
    `part5_ops` / `extra_dispatch`, `remote_surface.rs` `apply_thread_set_model`, `core/peer_exec.rs`
    `wait_child` and `wait_reply`, and `core/schedule_writes.rs` into `mcp/schedule` (stays in core). So S1 alone
    leaves 3 more back-calls than the ADR's done-when; the prep commit removes them.
  - S1/S2-prep commit `6d96e1281c`: 1 line, `core/host_options.rs:367` installing the in-place surface
    (`in_place_tools`) that the move commit replaces with the facade's `McpDispatch`.
- Probe `needs <MCP cluster>` on `6d96e1281c` (observed): 133 items at 190 lines, 118 methods and fields at 372
  lines, 12 `Inner` fields at 66 sites. The ADR's prep-commit target is 0 in all three; this branch widened
  visibility and finished the accessor rewrite in the move commit, where the compiler named each item. The end
  state compiles with no cycle (`cargo tree -p goat2-host-core -e normal,build,dev` names neither new crate).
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
| `goat2_waveb-s1-hostcore-mcp-dispatch` | Wave B lane (cc-02) | ADR slices S1 + S2 | pushed, PR opened by the coordinator (2026-12-10) |

## Verification Proofs

On `bd575ab11c`/`dffbc83e79` (Linux, cc-02; `dffbc83e79` only adds the test-host surface install):

- `cargo test --locked -p goat2-host-mcp-dispatch`: 519 passed, 1 ignored; integration test 1 passed.
- `cargo test --locked -p goat2-host-mcp --lib`: 244 passed.
- `cargo test --locked -p goat2-host-core --lib`: 931 passed, 2 failed, 2 ignored. The 2 (`bot::models::tests`, Open
  Gaps 4) fail the same way on `origin/goat2` `a7b3653fe4`.
- `cargo test --locked -p goat2-host --lib`: 108 passed.
- `cargo test -p goat2-host`, 34 integration binaries (every pen2/remote/peer binary and the MCP ones):
  `remote_dispatch_pen2` 121, `core_behaviour` 329, `pen_links_two_hosts` 49, `remote_panels` 33,
  `admission` 24, `remote_ui_thread_start` 23, `remote_devices` 15, `remote_settings` 14, all others in the set
  passed; 2 failures, both also failing on `origin/goat2` `a7b3653fe4` (Open Gaps 5, 6):
  `remote_settings_mcp::mcp_remote_redacts_remote_only_secrets_in_metadata_and_settings` and
  `remote_thread_view::an_artifact_another_machine_owns_renders_after_its_sha256_matches`. The first run without the
  surface installed in the test hosts failed 5 `remote_dispatch_pen2` tests with `unavailable`; `dffbc83e79` fixes
  the harness (production installs it in `server.rs`, the only non-test `HostOptions::new`).
- `cargo clippy --locked -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host-mcp -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`: clean
  (after two upstream fixes: the `goat2-host-cua` test-support fixture's `unwrap` (#5139) and a `needless_borrow` (#5155)).
- `cargo check --locked --workspace --all-targets`: clean.
- `cargo tree -p goat2-host-core -e normal,build,dev --prefix none | grep -cE 'goat2-host-(bot|mcp-dispatch)'`: 0.
- `python3 scripts/check-layers.py --manifests` and the `cargo metadata` form: ok, 53 crates, 0 violations.
- `cargo fmt --all --check`, `pnpm check:ratchets` (host-core-src-lines 129,115 / 152,090; goat2-host-src-lines
  14,351 / 14,355), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).

NOT RUN: the other facade integration binaries (about 115, none on the peer or MCP paths), the full workspace test
suite, macOS and Windows builds.

## Open Gaps

1. The desk lowers `host-core-src-lines` to the measured number after merge (`node scripts/check-ratchets.ts --lower`).
2. About 790 host-core items went from `pub(crate)` to `pub` for the new crate; S3/S4 can narrow the ones
   only the moved tests use behind `test-support`.
3. Slices S3 and S4 (bot hooks and `goat2-host-bot`), with the bot-side S1 items.
4. Upstream red, not from this branch: `goat2-host-core` `bot::models::tests::a_same_value_pick_through_the_thread_model_picker_is_the_persons_choice`
   and `an_explicit_unstarted_pick_is_never_moved_across_providers_but_the_first_start_pick_is` time out at
   "catalog published" on `origin/goat2` `a7b3653fe4` too (they wait for a provider's list to go empty after it
   listed models; #5147 keeps a cached catalog). Owner of #5147 to decide test or behaviour.
5. Upstream red, a remote secret leak: on `origin/goat2` `a7b3653fe4`, `provider.list {host}` returns the remote
   host's remote-only secret in `providers[].capabilityManifest.planTier` (`remote_settings_mcp`
   `mcp_remote_redacts_remote_only_secrets_in_metadata_and_settings`). The field came with #5147's capability
   manifest; the other remote fields in the same answer are redacted. Not code this branch moves.
6. Upstream red: `remote_thread_view` `an_artifact_another_machine_owns_renders_after_its_sha256_matches` gets the
   sandbox egress lock script prepended to the rendered artifact, which the test does not expect.
