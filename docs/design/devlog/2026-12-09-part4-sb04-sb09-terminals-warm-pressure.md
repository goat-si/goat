# Part 4 SB-04 + SB-09: Codex background terminals hold the idle reclaim, configurable reclaim, pressure-aware warm webviews

Part 4 ADEMark Memory & GPU lane, branch `goat2_part4_sb04_sb09_idle_terminals_warm_pressure`, base `origin/goat2` `3676f7f336`.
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
