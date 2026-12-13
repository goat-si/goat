# `goat2-host-core` Upward Structural Split (`P16-1`)

## Goal
Reduce `crates/goat2-host-core/src` production line count from `119,794` (`119,810` ceiling) to `<= 92,000` prod LOC via clean, incremental upward extractions with zero behavior change, zero new `goat2-host-core` dependencies (`host-core-internal-deps <= 35`), and lower `host-core-src-lines` ratchets in `scripts/ratchets.json` with each landed wave.

## Baseline & Audit Evidence
- Baseline commit: `3981a027f9` (`origin/goat2`, 2026-12-13).
- Observed via `pnpm check:ratchets` on `3981a027f9`:
  - `host-core-src-lines`: `119794 / 119810`
  - `host-core-internal-deps`: `35 / 35`
  - `host-core-inner-fields`: `60 / 61`
  - `host-core-inner-locks`: `28 / 29`
  - `goat2-host-src-lines`: `14354 / 14355`
  - `crates-without-layer`: `0 / 0`
  - `crate-layer-violations`: `0 / 0`

## Decisions
1. **Wave C1.1 (`appearance/`)**: Moved `store.rs`, `client_patch.rs`, `sanitizer.rs` (no `Host` dependency) into existing L2 `goat2-host-assets::appearance`, re-exported from `goat2-host-core::appearance`. Moved `appearance/mcp.rs` (only called by `goat2-host-mcp-dispatch`) into existing L7 `goat2-host-mcp-dispatch::appearance::mcp`. Zero new crates or runtime hooks.
2. **Wave C1.2 (`dev_import.rs`)**: Moved `dev_import.rs` staging, validation, and state-file logic into existing L4 `goat2-host-ports::dev_import` behind a 3-method `DevImportTarget` trait implemented by `Host` in `goat2-host-core::dev_import` (keeping the memory-turn-off revocation path and its regression test in place). Zero new crates or `host-core` deps.
3. **Wave C1.3 (`ws/`)**: Bumped `goat2-host-ws` from L5 to L6 (only L8 `goat2-host` depends on it) and moved `ws/remote_{panel,projects,settings,storage}` + their unit tests into `goat2-host-ws::ws_remote` behind `WsRemoteSurface` on `HostOptions::ws_remote`. Pure frame helpers stay in `goat2-host-peer` / `goat2-host-ports`.
4. **Wave C1.4 (`scheduled_tasks/`)**: Moved `ScheduledTaskService` pure store/CRUD/origin checks into L4 `goat2-host-ports::scheduled_tasks::service`, moved `scheduled_tasks/gate.rs` into L7 `goat2-host-mcp-dispatch::scheduled_tasks::gate`, and moved the background ticker, dispatch runner, watch settlement, webhook consumer, and tests into new L6 `goat2-host-scheduler` behind `SchedulerPort` on `HostOptions::scheduler_runner`.
5. **Wave C1.5 (`channels/slack_runtime/`)**: Moved `channels/slack_runtime*` + tests into new L6 `goat2-host-slack` behind `SlackRuntimeHandle` + `SlackRuntimePort` on `HostOptions::slack_runtime`.
6. **Ratchet lock-in**: Lowered `host-core-src-lines` ceiling in `scripts/ratchets.json` from `119810` to `110330` (`-9,480` prod LOC in Wave C1).
7. **Wave C2.1 (`control/`)**: Moved the control-plane runtime (`decommission/`, `fleet_http`, `gate`, `machine`, `provider`, `provider_diagnosis`, `remote_settings`, `repl`, `settings`, ~7.3k lines with their tests) into new L6 `goat2-host-control-runtime`, installed by `goat2-host` through `ControlRuntimePort` on `HostOptions::control_runtime`.
   - The port carries only the three Pen RPC handlers host-core's peer dispatch answers (`apply_peer_drain_action`, `handle_peer_decommission`, `handle_peer_forget`); a host opened without the runtime answers them `unavailable`.
   - `MachineDrainRegistry` and `DrainRegistryError` moved to `goat2-host-ports::control::machine`, with a `listen` guard that replaces the facade's own `DrainListenerGuard`.
   - The per-data-dir registry cache, `drain_registry_for_host`, `machine_drain_state` and `admit_placement_for_host` stay in `goat2-host-core::control::machine` as the single copy (placement admission and peer drain reads run inside host-core); the runtime re-exports them.
   - `authorize_control_write` became a free function in `goat2-host-control-runtime::control::gate` (an inherent `impl Host` cannot leave host-core); `McpSurface` and the control tests call it there.
   - The remote providers read timeout test moved with `remote_settings` into the runtime crate.
8. **Ratchet lock-in (C2.1)**: `host-core-src-lines` `110330` -> `103482` (`-6,848`), `goat2-host-src-lines` `14355` -> `14340`. `host-core-internal-deps` stays `35 / 35`.
9. **Wave C2.2 (`worktree/` upward L6 split + pure L1/L3/L4 extractions + `Inner` grouping)**:
   - **C2.2a (`worktree/` -> new L6 `goat2-host-worktree-runtime`)**: Moved `cleanup_run/{mod.rs, plan.rs}`, `handoff_person.rs`, `remove_host.rs`, `restore/{mod.rs, fresh.rs, in_place.rs}`, `wiring_scan.rs`, `cleanup_orphan_forks` (`wiring_cleanup.rs`), and all 73 worktree/orphan-fork tests into new L6 crate `goat2-host-worktree-runtime`, installed by `goat2-host` via `WorktreeRuntimePort` on `HostOptions::worktree_runtime` (`-4,040` prod LOC). Preserved `#5875` per-worktree cleanup preview timestamp handling in the moved files. Added `WeakHost` and unconditional `Host` accessors in `core/facade_access.rs` (including `session_alive_thread_ids`), keeping zero new `goat2-host-core` dependencies.
   - **C2.2b–C2.2f (host-free pure cores -> L1/L3/L4 + re-exports at old paths)**:
     - L1 `goat2-host-api`: `Refusal` (`api::commands`).
     - L2 `goat2-host-store`: re-exported `scrub_unified_patch_with` from `goat2-thread-store`.
     - L3 `goat2-host-projects`: pure `auto_pull` and `frames` (`StoreThreads` trait).
     - L4 `goat2-host-ports`: pure cores of `bot/{asks, models, model_policy, alerts, decisions, attention}`, `thread_actions/{mod, timers}`, `core/{sched, fork/merge*, tool_images, queue_policy, dedupe_cache, pr_sync_rechecks, redaction, thread_list, repository_keys}`, `mcp/{artifact_transfer, remote_dispatch_framing}`, and `grants`.
   - **`struct Inner` domain sub-structs**: Grouped 6 child-wait fields into `ChildWaitState` and 6 engine start/retirement/shutdown fields into `EngineLifecycleState` in `crates/goat2-host-core/src/core/mod.rs` (`host-core-inner-fields: 60 -> 50`, `host-core-inner-locks: 28 -> 20`).
   - **Allowlist preservation**: Updated `ENGINE_CWD_ALLOWLIST` in `scripts/lib/ratchets.ts` for the two moved files without changing total permitted counts (`wiring.rs` `3 -> 2` + `wiring_cleanup.rs` `1`; `repository_keys.rs` moved from `goat2-host-core` to `goat2-host-ports`).
   - **Ratchet lock-in (C2.2)**: Lowered `host-core-src-lines` `103482` -> `91381` (`-12,101` in C2.2; **`-28,413` total** from `119,794`, `619` lines below the `<= 92,000` target), `host-core-inner-fields` `61` -> `50`, `host-core-inner-locks` `29` -> `20`, and `goat2-host-src-lines` `14340` -> `14339`. `host-core-internal-deps` stays `35 / 35`.

## Active Branches/SHAs
| Branch | Scope | Tip or landed SHA (date) |
|---|---|---|
| `goat/cf70eac8` | Wave C1 (`appearance`, `dev_import`, `ws`, `scheduled_tasks`, `slack_runtime`) | landed `12240ab5fa` (#5842, 2026-12-13) |
| `goat2_p16-1-wave-c2` | Wave C2.1 (`control/` -> `goat2-host-control-runtime`) | landed `0bd32be3ff` (#5856, 2026-12-13) |
| `goat2_p16-1-wave-c2-2` | Wave C2.2 (`worktree/` -> `goat2-host-worktree-runtime`, pure L1/L3/L4 moves, `Inner` grouping) | code `d11a41ebb3` on base `281240dbbe` (2026-12-13) |

## Verification Proofs

### Wave C1 (`goat/cf70eac8`, landed `12240ab5fa`, #5842)
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 63 crates, 0 without a layer, 0 layer violations`
- `cargo fmt --all -- --check` -> exit 0
- `cargo clippy -p goat2-host-assets -p goat2-host-ports -p goat2-host-core -p goat2-host-ws -p goat2-host-scheduler -p goat2-host-slack -p goat2-host-bot -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings` -> exit 0
- `pnpm -r typecheck` -> exit 0
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines: 110330 / 110330`, `host-core-internal-deps: 35 / 35`, `host-core-inner-fields: 60 / 61`, `host-core-inner-locks: 28 / 29`, `goat2-host-src-lines: 14355 / 14355`, `crates-without-layer: 0 / 0`, `crate-layer-violations: 0 / 0`)
- `cargo test -p goat2-host-assets appearance` -> PASS
- `cargo test -p goat2-host-mcp-dispatch appearance` -> 6 passed, 0 failed
- `cargo test -p goat2-host-mcp-dispatch scheduled_tasks::gate` -> 1 passed, 0 failed
- `cargo test -p goat2-host-core dev_import` -> 3 passed, 0 failed
- `cargo test -p goat2-host-ws ws_remote` -> 16 passed, 0 failed
- `cargo test -p goat2-host-scheduler` -> 42 passed, 0 failed
- `cargo test -p goat2-host-slack` -> 38 + 1 moved attachment test passed, 0 failed
- `cargo test -p goat2-host-bot slack_runtime` -> 5 passed, 0 failed
- `cargo test -p goat2-host-bot cadence_tests` -> 1 passed, 0 failed
- `cargo test -p goat2-host --test dev_import --test mcp_schedule` -> 13 + 12 passed, 0 failed
- Review round 1: caught 2 P1 moved-test failures in `goat2-host-core` (`ui_projects_browse_open_and_create_run_here_for_a_full_peer`, `bot_channel_default_enabled_lists_connections_and_bypasses_dedupe`) and 1 P2 deleted remote `BotChannel` assertion. All 3 re-homed into `goat2-host-ws` and `goat2-host-slack` and verified green.
- NOT RUN (Wave C1): full `cargo clippy --workspace --all-targets -- -D warnings` (pre-existing untouched `dead_code` warning in an engine crate on macOS); full `cargo test --workspace`; `goat2-host-ports` unit test suite; edited `goat2-host/tests/remote_*` integration binaries.

### Wave C2.1 (`goat2_p16-1-wave-c2`, code `beba317e5d`)
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 64 crates, 0 without a layer, 0 layer violations`
- `cargo fmt --all -- --check` -> exit 0
- `node scripts/check-discipline.ts origin/goat2` -> `discipline: 0 finding(s)`
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines: 103482 / 103482`, `goat2-host-src-lines: 14340 / 14340`, `host-core-internal-deps: 35 / 35`, `host-core-inner-fields: 60 / 61`, `host-core-inner-locks: 28 / 29`, `crates-without-layer: 0 / 0`, `crate-layer-violations: 0 / 0`)
- `pnpm -r typecheck` -> exit 0
- `cargo clippy -p goat2-host-ports -p goat2-host-core -p goat2-host-control-runtime -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings` -> exit 0
- `cargo test -p goat2-host-control-runtime` -> 9 passed, 0 failed
- `cargo test -p goat2-host-mcp-dispatch --lib` -> 556 passed, 1 timing-sensitive paused-clock test (`force_stop_answers_when_the_engine_never_stops`) passed 1/1 on rerun with `RUST_TEST_THREADS=4`
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib control` -> 4 passed, 0 failed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --lib` -> 110 passed, 0 failed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test pen_links_two_hosts` -> 49 passed, 0 failed (before the fixture fix, 15 of 22 fleet drain/decommission tests failed with `unavailable`)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test remote_ui_thread_start` -> 24 passed, 0 failed
- Independent review: both reviewers flagged the same P1 (`crates/goat2-host/tests/pen_links_two_hosts.rs` needed `.with_control_runtime(...)` in `open_host_with_id`) and P3 (`handle_peer_decommission` / `handle_peer_forget` visibility narrowed to `pub(crate)`). Both fixed in `beba317e5d`. Note: tracing events in moved `control/` modules now emit under target `goat2_host_control_runtime::control::*` (unaffected under default level-only `GOAT2_LOG=warn`).
- NOT RUN (Wave C2.1): full `cargo clippy --workspace --all-targets -- -D warnings`; full `cargo test --workspace`; full `goat2-host-core --lib` rerun after `beba317e5d` (3 unrelated `worktree::host_tests::removal_tests` age-check tests failed on `066cccc0c7` without any diff under `worktree/`).

### Wave C2.2 (`goat2_p16-1-wave-c2-2`, code `d11a41ebb3` on base `281240dbbe`)
- `bash scripts/disk-preflight.sh` -> ok
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 65 crates, 0 without a layer, 0 layer violations`
- `cargo fmt --all -- --check` -> exit 0
- `node scripts/check-discipline.ts origin/goat2` -> `discipline: 0 finding(s)`
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines: 91381 / 91381`, `host-core-inner-fields: 50 / 50`, `host-core-inner-locks: 20 / 20`, `host-core-inner-pub-fields: 0 / 0`, `host-core-internal-deps: 35 / 35`, `goat2-host-src-lines: 14339 / 14339`, `raw-engine-cwd-reads: 0 / 0`, `rust-production-unwrap-expect: 1941 / 1943`, `crates-without-layer: 0 / 0`, `crate-layer-violations: 0 / 0`)
- `pnpm -r typecheck` -> exit 0 (on `4e0a59e676`; `d11a41ebb3` touches Rust + `scripts/ratchets.json` only)
- Non-test production build check: `cargo check -p goat2-host-worktree-runtime --lib` -> exit 0; `cargo check -p goat2-host --lib --bins` -> exit 0
- `cargo clippy -p goat2-host-api -p goat2-host-store -p goat2-host-projects -p goat2-host-ports -p goat2-host-core -p goat2-host-worktree-runtime -p goat2-host-mcp-dispatch -p goat2-host-ws -p goat2-host --all-targets -- -D warnings` -> exit 0 (verified across all 9 crates at `4e0a59e676` and re-verified on all 4 crates touched by `d11a41ebb3`)
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test -p goat2-host-ports` -> 301 + 1 passed, 0 failed
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test -p goat2-host-projects` -> 145 passed, 0 failed, 1 ignored
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib` -> 572 passed, 0 failed, 1 ignored
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ws --lib --test route_wire_classification` -> 440 + 4 passed, 0 failed, 1 ignored
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --lib --test dev_import --test mcp_part5_ops --test mcp_worktree --test projects_lifecycle --test remote_storage --test restore_setup_race --test thread_actions --test worktree_restore --test worktree_threads` -> 110 + 13 + 10 + 3 + 9 + 5 + 1 + 53 + 13 + 35 passed, 0 failed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test remote_panels` -> 33 passed + 1 (`remote_subscribe_vcs_status_branch_and_refresh_upstream_stream_live`) passed 1/1 on rerun
- `TMPDIR=/private/tmp RUST_TEST_THREADS=4 cargo test -p goat2-host-worktree-runtime` -> 70 passed, 1 ignored; 2 intermittent pre-existing `removal_tests::previewed` age-check flakes (`five_confirms_while_a_pass_runs_join_one_run` and `background_confirms_answer_at_once_and_progress_ends_with_the_report` passed 2/2 in isolated rerun; `an_open_terminal_keeps_its_worktree_in_the_plan_and_before_the_move` passed 1/1 with canonical `TMPDIR`)
- Independent review:
  - Reviewer B (slices C2.2b–C2.2f, `Inner` grouping, layering/ratchets): APPROVE (0 findings; exact 437 -> 437 test count preserved across all changed files).
  - Reviewer A (slice C2.2a worktree L6 & fixture wiring): Round 1 caught 3 P0 blockers (`remove_host.rs::holder_now` calling `test-support`-gated `Host::runtime_table()`, missing `.with_worktree_runtime(...)` in `crates/goat2-host/tests/mcp_part5_ops.rs`, and `peer_cleanup_run_key_is_durable_across_a_restart_and_never_runs_twice` in L6 `goat2-host-ws` missing `.with_worktree_runtime(...)`). Fixed in `d11a41ebb3` by adding unconditional `Host::session_alive_thread_ids()`, wiring `mcp_part5_ops.rs`, and relocating that restart test into L8 `crates/goat2-host/tests/remote_storage.rs`. Round 2: APPROVE (0 findings).
- NOT RUN (Wave C2.2): full `cargo clippy --workspace --all-targets -- -D warnings` (pre-existing untouched engine crate warning on macOS); full `cargo test --workspace`; `pnpm -r typecheck` rerun after `d11a41ebb3` (Rust/ratchet-only follow-up commit).

## Open Gaps
- Target met (`host-core-src-lines`: `119,794 -> 91,381 <= 92,000`; `host-core-inner-fields`: `60 -> 50`; `host-core-inner-locks`: `28 -> 20`; `host-core-internal-deps`: `35 / 35`).
- Follow-up (out of scope for this split): stabilize the pre-existing `worktree::host_tests::removal_tests::previewed` age-check race against background worktree index refresh.
