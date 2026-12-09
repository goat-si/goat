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
| `goat2_fix_remote_settings_debug_stack_margin` | stack margin lane | host-core peer dispatch, settings, command path | code `664019b8ec`, test fix `d6018258eb` (2026-12-09); PR opened from this branch |

## Verification Proofs

Production code of every run below is `664019b8ec` (later commits change only the test and this entry);
"baseline sources" are `f218e68581`.

- Red: `ws::remote_settings::tests::a_peer_settings_command_fits_a_small_thread_stack` (a peer
  provider change through `handle_peer_rpc_with_access` on a 1.25 MiB thread) aborts with a stack
  overflow on the baseline sources; smallest passing stack by bisection 1,659,904 B (1621 KiB).
- Green: the same test passes; smallest passing stack 845,824 B (826 KiB). Future sizes:
  `handle_peer_rpc_with_access` 6,008 B, `execute_peer_settings_frame` 2,368 B (both asserted
  <= 16 KiB; they were not the cause: the poll frames were). With the inner-result check of
  `d6018258eb` it passes again.
- `RUST_MIN_STACK=1572864`: no `remote_*` binary overflows (baseline: 12 of 18 overflow). In the first
  sweep all 18 passed; in the final sweep 17 passed and `remote_panels` hit the watcher flake below.
- `RUST_MIN_STACK=1048576`: 14 of 18 run without overflow (the four that overflow: bots, panels,
  settings_mcp, thread_view; before the pre-lock split and panel changes 7 of 18).
- `cargo fmt --all --check` -> exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` -> exit 0.
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines` 170278 / 170313).
- `node scripts/check-discipline.ts <merge-base> HEAD` -> 0 findings (against the moved `origin/goat2` tip it reports one
  finding in an untouched web test that landed on goat2 after the base).
- `cargo test --locked -p goat2-host-core --lib` -> 1454 passed, 1 failed:
  `scheduled_tasks::cadence_tests::ticker_loop_backs_off_on_claim_error_and_empty_due_claim_and_wakes_on_notify_or_shutdown`
  (shutdown within 500 ms) while the remote suites ran beside it; 5/5 green alone. Known load flake
  (2026-12-08-split-cua-desk.md).
- All 18 `remote_*` suites at the default stack and at `RUST_MIN_STACK=1572864`: 0 overflows; 17 green, `remote_panels`
  1 of 33 failed (`remote_subscribe_vcs_status_branch_and_refresh_upstream_stream_live`, a 10 s watcher wait). Same suite,
  4 runs each, same machine: baseline sources 1 failing run (that test plus
  `remote_files_list_read_write_search_watch_and_offline_refusal`), this branch 1 failing run (that test): an existing
  watcher timing flake, green alone.
- Review (Codex gpt-6.1-terra xhigh, read-only): APPROVE, no P0/P1; its P2 (the stack test checked only the outer RPC
  error) is fixed: the test now decodes the settings result and requires `Ok`.

NOT RUN: Linux and Windows stack measurements (the 1.25 MiB budget is measured on macOS arm64 only; Linux frame sizes
from #4714's gdb run match the macOS prologue sizes for the frames named above); full CI (merge freeze).

## Open Gaps

- P2: the remaining deep frames on these paths are the `execute_N` parts (up to 368 KiB), `handle_read_command`
  (224 KiB), `refresh_command` (148 KiB), `execute_forge_panel` (212 KiB) and `locked_admission` itself for
  shallow paths; 4 of 18 suites still overflow at 1 MiB. Next step if a path tightens again: the same hand-on split in
  the largest `execute_N`, or boxing large `CommandValue` fields in `goat2-contracts` once no open PR owns them.
