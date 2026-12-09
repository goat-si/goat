# Remote settings / peer command debug stack margin

## Goal

A peer command (remote settings, provider steps, thread controls and panels relayed over Pen 2) and
the serialized command path under it fit a debug test thread with safe headroom, on the same tokio
task, so task-locals (`caller_authority`, `send_trace`, git action progress, peer workspace binding,
brain deadline) and cancellation keep working. Follow-up to #4714, which left this chain with under
150 KB of a 2 MB debug test stack.

## Baseline & Audit Evidence

Baseline `f218e68581` (goat2, 2026-12-09).

- Observed: with `RUST_MIN_STACK=1572864`, 12 of the 18 `goat2-host` `remote_*` test binaries
  aborted with a stack overflow (bots, computer_use, devices, dispatch_pen2, panels, settings,
  settings_mcp, skills_mcp, source_control, storage, thread_view and `remote_settings`); 6 passed.
- Observed: `size_of::<CommandValue>()` is 7,336 bytes (`HostFrame` 7,456, `ClientFrame` 544).
  `CommandReply` is `Result<CommandValue, CommandError>`, so every reply temporary in an async fn
  (each `return Err(..)`, `?`, await output, `.map`) takes its own 7.3 KB slot of the debug frame.
- Observed, debug frame sizes from the test binary's prologues (`sub sp`), matching #4714's gdb
  numbers: `handle_merge_back_locked` 512,000 B, `handle_merge_back_pre_lock` 348,160 B,
  `execute_peer_settings_frame` inner match 319,488 B, `handle_peer_rpc_body` 282,624 B,
  `handle_read_command` 229,376 B, `execute_forge_panel` 217,088 B, `execute_N` parts up to 376,832 B.
- Observed: the macOS crash reports of the overflows give the chain: `handle_peer_rpc_with_access`
  -> `handle_peer_rpc_body` -> `handle_peer_rpc_ui_settings` -> settings match -> `WsHost::command`
  -> `handle_merge_back_inner` -> `handle_merge_back_locked` (or `pre_lock`) -> `execute` ->
  `execute_N`. A `Box::pin(..)` inside a frame moves the future to the heap but does not shrink
  that frame: the frame stays on the stack while it awaits.

## Decisions

- Same task, no `tokio::spawn` (#4714 tried spawning the peer settings command and three remote
  provider/settings tests failed on lost task-locals). Each large stage instead returns before the
  deep work runs, or the deep work is built and polled in its own boxed frame.
- `route_peer_rpc_body` (`mcp/remote_dispatch/peer_entry.rs`): an `#[inline(never)]` sync router
  sends thread control, thread panel, asset open, settings, projects and provider steps to their own
  boxed handlers; the rest still go to `handle_peer_rpc_body`, whose matching arm routes back.
- `boxed_command` (`ws/remote_settings.rs`): `WsHost::command` built and polled in its own frame,
  answering `Box<CommandValue>`; used by the settings match, provider steps and the panel handlers.
- `handle_merge_back_locked` and `handle_merge_back_pre_lock` (`core/commands.rs`,
  `core/commands/merge_back.rs`): the admission stages keep every guard, dedupe and receipt check;
  at each deep point (execute, fork execute, change/send first poll, reads, refresh, merge-back
  admission, secret answers) they hand the rest of the command (`LockedRest`, an `async move`
  block owning the guard, change fence and `FinishInFlight`) to a small driver through `hand_on`,
  which polls it after the admission frame has returned, in the same poll.
- Not taken: boxing `CommandValue` fields in `goat2-contracts` (shrinks every frame, but changes
  every constructor across crates, including ones owned by open PRs).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_remote_settings_debug_stack_margin` | stack margin lane | host-core peer dispatch, settings, command path | see PR |

## Verification Proofs

- Red: `ws::remote_settings::tests::a_peer_settings_command_fits_a_small_thread_stack` (a peer
  provider change through `handle_peer_rpc_with_access` on a 1.25 MiB thread) aborts with a stack
  overflow on the baseline sources; smallest passing stack by bisection 1,659,904 B (1621 KiB).
- Green: the same test passes; smallest passing stack 845,824 B (826 KiB). Future sizes:
  `handle_peer_rpc_with_access` 6,008 B, `execute_peer_settings_frame` 2,368 B (both asserted
  <= 16 KiB; they were not the cause: the poll frames were).
- `RUST_MIN_STACK=1572864`: 18 of 18 `remote_*` binaries pass (baseline 6 of 18).
- `RUST_MIN_STACK=1048576`: 14 of 18 pass after the admission splits (before them 7 of 18).
