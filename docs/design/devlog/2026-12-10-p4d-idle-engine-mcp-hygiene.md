# P4-D + PERF-P0-09 · Idle reclaim reaches ACP registry agents; lazy MCP proxies counted for their server

Branch `goat2_p4d-idle-engine-mcp-hygiene`, base `origin/goat2` `079b1487826`. Rows: PERF-P1-03 (P4-D idle engine
reclaim), PERF-P0-09 (external MCP hygiene). Class C3 (engine session wrappers, host diagnostics). Follows
[2026-12-09-p4d-idle-reclaim-title-guard.md](./2026-12-09-p4d-idle-reclaim-title-guard.md) and
[2026-12-08-perf-p0-09-mcp-lazy-spawn.md](./2026-12-08-perf-p0-09-mcp-lazy-spawn.md).

## Audit on `079b1487826`

Idle engine reclaim (P4-D) is in place:

- Policy: `crates/goat2-host-kit/src/idle_reclaim.rs:60` `idle_verdict`: not resumable -> `Keep` forever; background
  work -> look again; otherwise reclaim after 30 s (120 s for the warm slot). Times: `crates/goat2-contracts/src/limits.rs:136-145`,
  per machine through `GOAT2_ENGINE_IDLE_RECLAIM_{FOCUSED,UNFOCUSED}_SECS` (bounded, `idle_reclaim.rs:86-121`).
- Actor: `crates/goat2-host-core/src/core/actor/session.rs:90` `reclaim_idle_engine` stops only a resumable session
  whose card holds its engine reference, with no open sign-in, request or continuation (`session_holds_work`) and no
  driver background work; it logs `stopping engine process` with `why = "idle"` (`session.rs:534`). A quiescent actor
  leaves memory after `ACTOR_IDLE_RETENTION_SECS` (`session.rs:179` `evict`).
- Drivers: trait defaults `is_resumable` / `has_pending_background_work` = false
  (`crates/goat2-engine-api/src/lib.rs:1817-1825`); Codex, Claude, Pi and the SDK helper say resumable; ACP
  (`crates/goat2-engine-acp/src/engine/session_engine.rs:725`) only with session/load or session/resume.
- Process trees: engines start as group leaders on Unix and in a kill-on-close Job Object on Windows
  (`crates/goat2-engine-api/src/spawn_guard.rs:169`, `windows_job.rs`), so provider-spawned MCP servers stop with
  their engine.

External MCP (PERF-P0-09) is in place:

- No host-boot spawn: GOAT-configured servers reach only a starting session (`core/actor/permit.rs:672-728`), only when
  its capability ceiling allows personal vaults; OAuth servers also pass the bot allowlist
  (`core/mcp_oauth_scope.rs:19`); a bot with narrowed tools does not run at all (`bot/tools.rs:73` `refusal`). GOAT 2
  has no per-project server settings, so host settings -> session ceiling -> thread session are the tiers, and nothing
  is shared between sessions.
- Lazy start and idle TTL: opted-in stdio servers (`HostSettings.mcpLazyStartServers`, empty by default) go through
  `goat2-acp-mcp-bridge lazy-stdio` (`core/mcp_lazy.rs:15`, called at `permit.rs:720` and `:866`): started on the first
  real request, stopped after `MCP_LAZY_IDLE_RECLAIM_SECS` (120 s), reaped through a group-leading reaper
  (`crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs:1044`, `:1204`). The default stays eager, by the owner's decision
  (servers that keep state lose it when reclaimed; lane doc `docs/lanes/goat2_perf_mcp_hygiene.md` 3.7).

Gaps found and fixed here:

1. **Registry ACP agents were never reclaimed.** `OnLaunch` (`crates/goat2-host-engines/src/engine/acp/session.rs`), the
   wrapper around every registry agent session, did not forward `is_resumable` or `has_pending_background_work`, so
   the trait default (false) reached the actor and `idle_verdict` said `Keep`: an idle registry agent kept its
   process for the life of its thread, where before P4-D it stopped after 10 minutes. `SigninPending`
   (`crates/goat2-engine-acp/src/engine/signin.rs`), the handle of an ACP session whose start asked for a sign-in, had
   the same hole. `OnLaunch` also dropped `program_status` (implemented by `AcpSession`), so a registry agent updated
   on disk was never restarted before its next turn, and `running_program`, `reports_turn_started`, `goal_control`,
   `stop_held_turn`, `native_skill_snapshot` and `goal_recorded`.
2. **Lazy MCP proxies were counted as the built-in server.** Telemetry attributed every `goat2-acp-mcp-bridge` child of
   an engine to the built-in `goat` server (`crates/goat2-host-diagnostics/src/mcp_telemetry/mod.rs`
   `engine_children`). A lazy proxy is that executable, so an opted-in server's whole tree (proxy, reaper, real server)
   was reported under `goat` and the server itself showed 0 processes: the one place that shows whether lazy start
   and reclaim pay off showed nothing.

## Changes

- `OnLaunch` forwards every `EngineSession` method to its session.
- `SigninPending` reports the live agent's `is_resumable` and `has_pending_background_work`; with no agent running
  it reports false (there is no process to stop).
- `AcpSession::has_pending_background_work` (review round 1, P1; GOAT 1 checks the same before an unload,
  `apps/server/src/orchestration-v2/ProviderSessionManager.ts:1839` @ `916b5ccc1b2`): true while a client terminal's
  command still runs after its turn (stopping the session disposes it, `client_terminals.rs` `dispose_all`), while a
  wake the agent sent is still buffered in the driver, or while the driver still holds a turn open. A wake already
  offered to the host is covered by the host's own continuation check.
- Telemetry: `procs::lazy_stdio_launch` finds ` lazy-stdio ` in a bridge child's command and returns the launch after
  each ` -- `; such a child is matched against the configured launches (same digest match as a direct child; a text
  counts only when it equals a configured launch, so a ` -- ` inside the cache path cannot mislead it) and never counts
  as the built-in server. The marker is searched instead of read from a fixed token because the bridge's path
  may hold spaces (macOS app bundles).

## Proofs

Commits `ef4ce221802` (fix) and `baf0af32e12` (review round 1) on lidge (Linux x86_64), `RUST_TEST_THREADS=4`.

- Failing first (tests only, production code at base): `on_launch_forwards_idle_reclaim_and_program_state` panicked on
  `is_resumable`; `a_session_started_after_a_signin_reports_its_agent_s_resumability` got `false` for a live agent
  with loadSession; `an_on_demand_proxy_counts_for_its_server_and_not_for_the_builtin` got `(0, 0)` processes for the
  opted-in server. All three pass with the fix.
- Round 1 fix, failing first: with `AcpSession::has_pending_background_work` taken out,
  `client_terminals::a_command_still_running_after_its_turn_is_background_work` failed at its "running command keeps
  the session" assertion; it passes with it. `client_terminals::tests::has_running_follows_each_terminal_until_exit_or_release`
  covers the terminal predicate.
- `cargo test --locked --no-fail-fast -p goat2-host-diagnostics -p goat2-host-engines -p goat2-engine-acp` on `baf0af32e12`:
  exit 0, 1125 passed, 0 failed across 36 test targets.
- `cargo clippy --locked --no-deps -p goat2-host-diagnostics -p goat2-host-engines -p goat2-engine-acp --all-targets -- -D warnings`: exit 0.
- `cargo check --locked --workspace --all-targets`: exit 0. `cargo fmt --all --check`: clean.
- `pnpm check:ratchets`: exit 0, no ceiling raised. `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Windows `cfg` hygiene: the diff adds no `cfg`-gated code or platform-only imports; `lazy_stdio_launch` is used on
  every platform (the process table is empty off Unix).
- Review: Codex `gpt-6.1-terra` xhigh. Round 1: one P1 (a reclaimed registry agent would kill a client terminal still
  running after its turn) and two P2 (a session started fresh after a sign-in keeps an empty engine reference; telemetry
  split at the first ` -- `). The P1 and the ` -- ` P2 are fixed above. Round 2: PASS (P1 closed), two P2 left to fix forward (Open below).

NOT RUN: `cargo test --workspace`; macOS and Windows runs (no Windows target installed on this machine; the change adds
no `cfg`-gated code); a live registry agent reclaim and a live diagnostics read with an opted-in server.

## Open

- A wake the host cancelled or refused while queued, or one buffered without an offer, stays in the driver's
  `state.wake` and keeps the session from the idle reclaim (review round 2, P2). No worse than the base, where every
  registry agent was kept; the fix is a discard or expiry path for held wakes, with tests.
- Telemetry tries each ` -- ` of a proxy; a suffix of the server's own arguments that equals another configured launch
  makes the proxy match two servers, and it is then left unattributed (fails closed; review round 2, P2).
- A session that went through a sign-in and then started a new conversation (no `resume` in its spec) keeps an empty
  engine reference on its handle, so the actor's reference check still keeps it (as before this change). Carrying the
  new reference from `SigninPending` to the actor and card is a separate fix.
- Telemetry matches a configured executable by its first whitespace-separated token, so a configured command whose
  path holds spaces is not attributed (direct or proxied; unchanged here).
- Windows hosts still start opted-in servers with the session: `lazy_stdio.rs` has no Job Object stop yet, and the
  file is over the 1,000-line limit for production files, so it needs a split before it grows.
- An unopted server is still eager and lives with its session; flipping the default stays the owner's decision.


