# Part 4 SB-04 + SB-09: Codex background terminals hold the idle reclaim, configurable reclaim, pressure-aware warm webviews

Part 4 ADEMark Memory & GPU lane, branch `goat2_part4_sb04_sb09_idle_terminals_warm_pressure`, base `origin/goat2` `1499d85ff9` (code read at `3676f7f336`, unchanged there).
Rows: SB-04 (idle engine process reclaim), SB-09 (webview pool and GPU IOSurface reduction). Class C3 (engine lifecycle) + UI perf.

## Baseline (read from code at `3676f7f336`)

- SB-04 landed in P4-D (#4698, `4a80abe0d0`): idle resumable engines stop after 120 s (warm slot) / 30 s (others), a
  non-resumable engine or one with background work is kept, the next turn resumes the same engine reference
  (`crates/goat2-host-kit/src/idle_reclaim.rs`, `crates/goat2-host-core/src/core/actor/session.rs`).
- Gap 1 (safety): the Codex driver's busy state (`crates/goat2-engine-codex/src/engine/actor_loop.rs` `is_quiet`) does not
  know Codex background terminals (unified exec PTY processes that outlive a turn: a dev server, a watcher). Codex
  0.167.0 lists them with `thread/backgroundTerminals/list`. With the 30 s unfocused reclaim a background `pnpm dev` the
  agent started dies 30 s after the turn ends (before P4-D: after 10 min). GOAT 1 asks Codex before a reload stops the
  process (`apps/server/src/orchestration-v2/Adapters/codexThreadStatuses.ts` `terminalsRunning`, origin/dev
  `905c3e48af9`): any answer except method-not-found (-32601) with an empty `data` counts as running.
- Gap 2: the reclaim times are compile-time constants; there is no way to tune them on a machine.
- SB-09 landed in P4-E (#4701, `817a27162d`): warm cap 3 / idle TTL 90 s, hibernation poster, hidden GPU layers dropped.
- Gap 3: the warm set ignores memory pressure: a machine the host reports as memory-critical still keeps 3 warm idle
  guests (each a renderer process with GPU surfaces) for 90 s.
- Gap 4: `apps/web/src/v1/components/chat/ThreadDetailsControl.tsx` keeps a permanent `will-change: scale` layer on an
  always-visible composer control (the scale only animates on `:active`).

## Plan

1. Codex driver (`goat2-engine-codex`): parse `processId` on CommandExecution items; remember each Codex thread
   (main or native subagent) that ran a PTY process; when the driver is otherwise quiet, ask
   `thread/backgroundTerminals/list` for those threads (pure state machine `engine/terminal_watch.rs`). While a probe
   is out or a terminal runs, the driver is busy: `has_pending_background_work` is true (host reclaim keeps the
   engine) and the driver's own idle exit stays disarmed. A running answer is checked again every 15 s; v1's rule
   decides running (only -32601 or an empty page is "none"). The fake Codex answers an unscripted list with an empty page,
   like its other out-of-band reads.
2. Host options: `GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS` / `GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS` override the two
   reclaim times (pure parser in `goat2-host-kit::idle_reclaim`, bounded 5..=600 s, invalid -> default). Added to
   `HOST_RUNTIME_ENV_KEYS` so agents' children never inherit them.
3. Web warm set: `browserWarmLimits(memoryTone)` -> ok 3 / 90 s, elevated 1 / 45 s, critical 0 / 20 s. Protected,
   agent-owned, unknown and new tabs are kept as before. `Goat2BrowserHost` reads the local host_status memory pressure
   and uses the limits for both the selection and the re-check deadline.
4. Drop the permanent `will-change-[scale]` on ThreadDetailsControl.

## Proof plan

Red-first: terminal_watch unit tests and a fake-Codex engine test (a background terminal keeps the driver busy and
blocks its idle exit; an empty list lets it exit); env parser tests; warm-limit tests. Then `cargo test` on
goat2-engine-codex, goat2-host-kit, goat2-engine-api, goat2-host-core lib idle tests; desktop/web typecheck + vitest for
touched dirs; `pnpm check:ratchets`; `v1-lift --check`; `check-discipline`.

## A-Gate (Codex `xai/grok-4.7` xhigh, round 1, read-only)

No P0. Folded:
- P1: `processId` is often null on `item/started` and a native subagent's command never reaches the owned-item path,
  so it cannot gate the probe. The driver now asks on every transition to quiet, for its own thread and every native
  subagent thread seen in this process (cap 256), like v1's root plus descendants (`CodexAdapterV2.ts:6480-6497`).
- P1: the list counts as out from the quiet edge itself (`TerminalWatch::due` runs in the loop before `publish_busy`),
  so the host's reclaim never sees a quiet gap; it is sent with `optional_read` and a 10 s limit (no deadline in
  `deadline_for`, so `request_value` would wait forever, and a retired connection would kill the terminal).
- P2: `thread not found` (-32600) counts as gone (the thread is forgotten); a page with a non-null `nextCursor` counts as
  running. The override spec is: integers clamp to 5..=600 s, anything else keeps the default.
- P3 confirmations: cap 0 keeps visible/protected/agent/unknown/new tabs; the deadline uses the same TTL; local
  host_status, not the fleet sample. Stop and other `stop_session` callers do not consult the terminal state (only the
  idle paths read `is_quiet`), as in v1.

## Proofs (observed on this branch, juns-Mac-Studio, macOS)

Base: the branch was cut from `origin/goat2` `1499d85ff9` (the code read above is unchanged there). Slice commit `635839d77e`.

- Failing first: `terminal_watch` tests 4 of 5 failed against stub bodies; the engine test
  `a_background_terminal_keeps_the_process_until_codex_lists_none` failed ("busy while a terminal may run") with the
  `poll_terminals()` call disabled and passes with it; `idle_ttl_override` did not exist (compile failure); the three
  new warm-set tests failed before `browserWarmLimits`/`localMemoryTone` existed.
- `cargo test --locked --no-fail-fast -p goat2-engine-codex`: every target passes except `--test items` 27/2, whose two
  goat_call screen-routing failures reproduce unchanged with this slice stashed (pre-existing on base).
- `cargo test --locked -p goat2-host-kit -p goat2-engine-api -p goat2-host-engines`: 0 failed.
  `cargo test -p goat2-host-core --lib idle_reclaim_tests`: 7 passed.
- `cargo test -p goat2-parity`: library and fake tests pass; `--test goat2_runner` fails 5 scenarios with "the host has
  threads the scenario does not name", identical on an origin/goat2 build without this slice (review worktree,
  `3676f7f336`); the Codex stream reports `outbound_mismatches: []` with the new list in place.
- `cargo clippy -p goat2-engine-codex -p goat2-host-kit -p goat2-engine-api -p goat2-parity -p goat2-host-core --all-targets -- -D warnings`:
  clean. `cargo fmt --all --check`: clean.
- `apps/web: vitest --project unit src/v1/seam/goat2/browser src/v1/browser src/v1/components/chat`: 27 files, 174 tests passed.
  `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/desktop typecheck`: exit 0.
- `pnpm check:ratchets`: pass, no ceiling raised. `python3 scripts/v1-lift.py --check`: 0 problems (ThreadDetailsControl
  recorded as adapted). `node scripts/check-discipline.ts origin/goat2`: 0 findings.

NOT RUN: `cargo test --workspace`; goat2-host integration suites (`core_behaviour`, `admission`: no host-core logic changed
besides option parsing); `apps/desktop` vitest (no desktop file changed); Windows/Linux runs; a live-app RSS/IOSurface
measurement (needs a packaged Dev app with several idle tabs under induced memory pressure); a real Codex app-server run
with a live background terminal (proved against the recorded fake only).

## C-Gate (Codex `xai/grok-4.7` xhigh, round 1 on `635839d77e`)

No P0. Folded:
- P1: the loop asked only after a `select` step, and a fresh watch started checked, so a turn that started and ended
  inside one batch of queued events (a resumed busy thread whose turn ends before the loop runs, drains inside internal
  answers, early-buffer replays) was never seen busy and no list was asked. Now every turn or item notification in
  `handle_inbound` (the funnel of every replay) marks the watch unchecked and drops a list already out, and a thread that
  resumed busy starts unchecked. New engine test
  `a_resumed_busy_thread_that_ends_with_a_terminal_running_keeps_the_process`: fails with the old behaviour restored
  ("busy while the resumed turn's terminal may run"), passes with the fix.
- P2: a subagent thread first seen while quiet now forces a list; an empty page counts as none whatever its cursor (v1),
  so an endless cursor cannot pin the process. The override overflow finding does not apply (`Duration::from_secs`
  takes any `u64`); the parser now clamps the seconds first anyway, with a test.
- P3: only a message starting with `thread not found` drops a thread; the critical-pressure comment says what the code does.

After the fold: `cargo test --locked --no-fail-fast -p goat2-engine-codex -p goat2-host-kit`: all pass except the
pre-existing `--test items` 27/2; `--test engine` 143/143 in 2 of 3 full runs. The third run failed
`direct_goal_control_pause_and_clear_call_goal_rpcs_without_synthetic_assistant_turns` in its shutdown helper (a late
`ProviderUsage` event before `Exited`): the same flake the P4-D devlog records for this test, and it passed 6/6 alone.
Clippy (`-D warnings`) and fmt clean; warm-set vitest 11/11.
