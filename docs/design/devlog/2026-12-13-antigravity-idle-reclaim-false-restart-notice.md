# Antigravity (`agy`) False "server restart" Notice on Idle Engine Reclaim & Resume

## Goal
Stop Antigravity (`agy` 1.5.30) threads from falsely telling users "the server restarted" when GOAT reclaims an idle `agy acp` process and resumes the session on the next turn, while preserving honest restart/crash reporting on genuine unexpected exits or host restarts, verifying and closing any gaps in `has_pending_background_work`, and reducing unnecessary Antigravity cold-resume churn under normal host pressure without breaking memory budgets.

## Baseline & Audit Evidence
- Baseline commit: `5b77bd918e` (`origin/goat2`, 2026-12-13).
- Work class: **C3** (crosses `goat2-engine-api`, `goat2-host-kit`, `goat2-host-core`, `goat2-host-engines`, and `goat2-engine-acp` boundaries; adds a defaulted `EngineSession::shutdown_for_idle_reclaim` method and tunes idle-reclaim policy).

### Question 1 — Exact Mechanism of the False Notice
- **Observed now (binary inspection of `agy` 1.5.30 + code audit of `crates/goat2-engine-acp/src/`):**
  - `agy` 1.5.30 contains the internal system notice templates:
    - `[Notice] All your subagents and background tasks have been stopped due to %s. If you want a subagent to continue working, it needs to be revived by sending it a new message. If resuming work, please check on status and restart as needed.`
    - `[Notice] All your background tasks have been stopped due to %s. Interrupted subagents are being resumed automatically and may report back on their own. Please resume your work and restart tasks as needed.`
  - `agy` fills `%s` with `"server restart"` and injects it internally via its `MessageDeliveryHook` as a `<SYSTEM_MESSAGE>` (`[Message] ... sender=system priority=... content=[Notice] ...`) directly into the LLM prompt context when a fresh `agy acp` process resumes an existing conversation via `session/resume`.
  - It is **not** sent over GOAT's outbound ACP wire, so GOAT cannot strip it before `agy` injects it into the model prompt.
  - On GOAT's inbound ACP wire (`crates/goat2-engine-acp/src/engine/shared_rpc.rs:133-138`), pre-turn non-metadata `session/update` frames are already dropped before `any_turn_started`; however, if an `agy` build emits an in-turn `session/update` `notice` carrying that exact false `"stopped due to server restart"` text on a planned idle-reclaim resume, GOAT should filter it defensively as well.

### Question 2 — `has_pending_background_work` & Idle Reclaim Safety Audit
- **Inferred from reading code (`crates/goat2-engine-acp/src/engine/session_engine.rs:726-743`, `crates/goat2-host-core/src/core/actor/session.rs:90-116,524-531`, `crates/goat2-host-core/src/core/actor/handle_permits.rs:342-359`):**
  - Active `agy` subagents: guarded by `state.subagents.has_running()` in `AcpSession::has_pending_background_work()` and `!self.live_subagents.is_empty()` in `Actor::session_holds_work()` / `Msg::IdleCheck`.
  - Active `agy` native background commands & client terminals: guarded by `terminals.has_running()`, `state.turn.is_some()`, `state.wake.is_some()`, and `state.outliving_commands.any_live(now, background_command_hold)`.
  - GOAT-managed terminals (`goat2-host-terminal`) and launched GOAT child threads (`task.create` / `thread.launch`): run independently of the parent's `agy acp` process, so reclaiming an idle parent `agy` process does not kill them; when a GOAT child reports back, GOAT wakes and resumes the parent thread (which previously hit the false `"server restart"` notice!).
  - **Honesty gap found in Dual A-Gate (Codex Opus P1-1):** `OutlivingCommands::prune` dropped commands once `BACKGROUND_COMMAND_HOLD` (30 min) elapsed without receiving an end report. If a command was still running after 30 min, idle reclaim would stop `agy` and kill it; claiming a clean idle reclaim with nothing interrupted would be inaccurate. Fixed by tracking `expired_count` in `OutlivingCommands` and refusing to record the planned idle-reclaim marker whenever `had_expired()` is true.
  - **Defense-in-depth hardening in `AcpSession::has_pending_background_work()`:** Added `state.starting`, `!state.pending.is_empty()`, and `mcp_over_acp.has_in_flight()` checks (actor-level `Phase::Idle` / `session_requests` already guard these in production, and checking them directly on `AcpSession` closes any direct-caller or teardown race window).

## Dual A-Gate Pre-Build Audit Resolution
- **Codex / Claude Opus 5.5** (`0 P0, 1 P1, 9 P2`) & **Antigravity / Gemini 4 Neon** (`0 P0, 5 P1, 4 P2`):
  - **Codex P1-1 + Antigravity P2-2 (expired outliving commands & untracked `IsDaemon: true` honesty):** Added `OutlivingCommands::expired_count` / `had_expired()` and refused planned idle-reclaim markers if any command expired unreported; tightened clarification text to state accurately that GOAT cleanly stopped and resumed this idle Antigravity process to save memory (no host restart/crash) without overclaiming about untracked daemons or using parser trigger words (`subagent`, `background task`, `completed`).
  - **Antigravity P1-1 + Codex P2-1/P2-2 (teardown TOCTOU / deadlock / timeout race):** Unified `Shared::stop_inner(reason, planned_idle)` claiming teardown via `stopping.compare_exchange(false, true)`, checking `State::has_pending_work` without re-locking, checking `!was_closing && !terminals_running && !mcp_in_flight`, and recording the marker inside `on_exit_inner` **only after `child.shutdown().await` completes** with zero pending work and zero expired commands (so `ENGINE_SHUTDOWN_BUDGET` cancellation or concurrent crash never leaves a marker). Replaced stringly-typed `why == "idle"` in `Actor::stop_session_inner` with an explicit `idle_reclaim: bool`.
  - **Antigravity P1-2 (30s pressure-spike recheck cadence):** Kept `Actor::arm_idle()` using the base unfocused TTL (`30s`), and applied Antigravity's extension + `base.unfocused` recheck cap inside `reclaim_idle_engine()`.
  - **Antigravity P1-3 + Codex P2-6/P2-7 (env override equal to default, partial test overrides, memory-specific pressure gate):** Snapshotted `idle_stop_env_overridden` once at `HostOptions::new_with_pressure_rollout` via `ttl_override_active_in_env()`, required both `idle_stop` and `idle_stop_unfocused` to equal defaults before extending, and keyed the pressure fallback on `memory_pressure_active(snapshot)` (`Signal::Memory != Ok` or overall `Level::Critical`) so CPU/Disk elevated pressure does not induce extra Go cold starts.
  - **Antigravity P1-4 + Codex P2-3/P2-4 (ACP v2 multi-block echo & empty-turn guard):** Checked `blocks.len() <= synthetic_prefix_len` so an empty turn never sends a synthetic clarification alone; updated `ActiveTurn::consumes_echoed_prompt` to consume sequential multi-block `user_message_chunk` echoes without `messageId`; kept `idle_reclaim_clarification` separate from `preamble` / `send_gate` and restored it only on `PromptNotSent::{Refused, Stopped, NotWritten}`.
  - **Antigravity P1-5 + Codex P2-5/P2-9 (`suppress_false_restart_notice` lifecycle & handshake guards):** Bound notice suppression to `State::suppress_false_restart_notice_turn_id: Option<String>` transferred only when `sent_clarification` is true (survives slash-command turns, automatically inactive on all later turns across all 4 settlement paths with zero edits to `shared_settle.rs`), cleared stale markers on `session/new` retirement fallback, and gated arming on `resume_id == Some(session_id)`, `EngineDriver::Antigravity`, and non-probe/text-gen/sign-in/strict-MCP sessions.

## Decisions
1. **Honest Planned Idle-Reclaim Tracking (`EngineSession::shutdown_for_idle_reclaim` + `IdleReclaimedSessions`):**
   - Added defaulted `async fn shutdown_for_idle_reclaim(&self) { self.shutdown().await; }` to `EngineSession` (`crates/goat2-engine-api/src/lib/session.rs`), forwarded it in `OnLaunch` (`crates/goat2-host-engines/src/engine/acp/session.rs`) and `SigninPending` (`crates/goat2-engine-acp/src/engine/signin.rs`), and called it from `Actor::stop_session_inner` (`crates/goat2-host-core/src/core/actor/session.rs`) via an explicit `idle_reclaim: bool` parameter (set `true` only by `reclaim_idle_engine`).
   - Stored a bounded, clone-shared `Arc<IdleReclaimedSessions>` registry (max 512 entries, FIFO eviction, keyed by `(provider_instance_key, session_id)`) on `AcpEngineFactory` (`crates/goat2-engine-acp/src/engine/idle_resume.rs`). Because it lives on the host-lifetime factory (not on `Actor`), it survives `Actor::evict` after `ACTOR_IDLE_RETENTION_SECS` (60s), while automatically starting empty after a genuine `goat2-host` restart.
   - `Shared::stop_for_idle_reclaim()` delegates to `Shared::stop_inner("idle", true)`, which atomically claims teardown via `stopping.compare_exchange(false, true)`, records `!was_closing && !terminals_running && !mcp_in_flight && child_alive_before_stop`, awaits `child.shutdown()`, and records `(provider_instance_key, session_id)` inside `on_exit_inner` **only after `child.shutdown()` completes** and `wake_gate` + `state` lock confirm zero pending work and `!state.outliving_commands.had_expired()` (covering both hold expiry and capacity eviction). Any concurrent crash, `ENGINE_SHUTDOWN_BUDGET` timeout drop, non-idle `stop()`, `force_stop()` (even when losing `stopping`), or unexpected `on_exit()` leaves no marker and clears any stale entry. Repeat `stop_for_idle_reclaim()` calls are idempotent.
   - On `session/resume` success (not stale-resume `session/new` fallback, which clears any stale marker), `AcpEngineFactory::handshake` checks eligibility (`resume_id == Some(session_id)`, `EngineDriver::Antigravity`, non-probe/text-gen/sign-in/strict-MCP) before atomically consuming (`take`) the marker:
     - Arms a one-shot neutral clarification block (`state.idle_reclaim_clarification`) scoped strictly to this single resume turn, prepended to the first non-slash, non-empty `session/prompt` turn (separate from `state.preamble` so it never triggers memory `send_gate`, and restored only on `PromptNotSent::{Refused, Stopped, NotWritten}`, never on `Failed`/`Unknown`).
     - Arms `state.suppress_false_restart_notice_turn_id` on the turn carrying the clarification (matched against active `turn.turn_id`) to defensively drop any inbound ACP `session/update` `notice` matching `agy`'s exact `"stopped due to server restart"` templates during that resumed turn, automatically inactive on all later turns across every settlement path.
     - Note on ACP v1 vs v2 echo suppression: `ActiveTurn::consumes_echoed_prompt` consumes sequential multi-block `user_message_chunk` echoes on ACP v2; ACP v1 sessions (including the current `agy` mock negotiating `protocolVersion: 1`) skip chunk-echo matching by design, so the clarification intentionally avoids Antigravity injected-text parser keywords (`subagent`, `background task`, `completed`).
2. **Antigravity Idle TTL Evaluation & Pressure-Aware Tuning (`crates/goat2-host-kit/src/idle_reclaim.rs`):**
   - Baseline defaults (`ENGINE_IDLE_RECLAIM_FOCUSED_SECS = 120`, `ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS = 30`) are aggressive for `agy acp` cold-resume (full Go process startup + ACP `initialize`/`authenticate`/`session/resume` + internal restart notice injection).
   - Trade-off: an idle `agy acp` process holds ~100–250 MB RSS. Extending only `EngineDriver::Antigravity` to `ANTIGRAVITY_IDLE_RECLAIM_FOCUSED_SECS = 300` (5 min, still half of `ENGINE_IDLE_STOP_SECS = 600` and far more conservative than GOAT 1's 30m/4h) and `ANTIGRAVITY_IDLE_RECLAIM_UNFOCUSED_SECS = 120` (2 min) **only when**:
     1. `!memory_pressure_active(snapshot)` (Memory signal `Elevated`/`Critical` or overall `Level::Critical` immediately reverts to standard `120s / 30s`, while non-memory CPU/Disk/Thermal `Elevated` does not trigger extra Go cold starts), AND
     2. Neither `GOAT2_ENGINE_IDLE_RECLAIM_*_SECS` env vars (even when explicitly set equal to the default, snapshotted once in `HostOptions::idle_stop_env_overridden`) nor custom caller/test `HostOptions` overrode either default TTL.
   - `Actor::arm_idle()` remains at the base unfocused TTL (`30s`), and while extended `CheckAgainIn` is capped to `base.unfocused` (`30s`), so a mid-idle memory pressure spike triggers prompt reclaim within one sample + 30s rather than waiting 5 minutes.
3. **Upstream `agy` CLI Note (no external issue filed):**
   - An upstream `agy` CLI report is warranted: `agy acp` currently emits `[Notice] All your subagents and background tasks have been stopped due to server restart...` unconditionally on `session/resume` across process restarts even when the prior `agy acp` process exited cleanly via stdin EOF/SIGTERM with zero active subagents or background tasks. Upstream should either suppress the notice when no subagents/background tasks were interrupted on clean shutdown or accept a clean-shutdown/idle-resume signal on `session/resume`.
4. **Hard Invariants:**
   - `crates/goat2-host-core/src/` net production lines vs `HEAD`: `<= 0` (logic delegated to `goat2-host-kit::idle_reclaim`; `send_decline` and `finish_session_drop` deduplicated in `actor/session.rs` with doc comments preserved).
   - Every touched Rust file `< 1,000` lines (largest touched Rust file is `crates/goat2-engine-acp/src/engine/shared_rpc.rs` at 938 lines; zero edits to `antigravity.rs`, `flavor.rs`, `permit.rs`, `protocol_v2_tests.rs`, or `shared_settle.rs`).
   - `apps/mobile/` untouched (`0` lines).
   - Note on other planned idle restarts: provider program-update idle restarts (`handle.rs:342-352`) still use `stop_session` and are intentionally left out of scope (known follow-up; GOAT 1's `RestartBackgroundNote.ts` naming specific cancelled work on unclean restarts is also a separate follow-up).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/18688598` | current lane | Antigravity idle-reclaim resume fix + TTL tuning | base `5b77bd918e` (2026-12-13) |

## Verification Proofs
- **Dual C-Gate Pre-PR Independent Code Review (both PASS, `0 P0`, `0 P1`):**
  - **Antigravity / Gemini 4 Neon:** Round 1 (`0 P0, 1 P1, 4 P2`: `force_stop` marker clear when losing `stopping` to `stop_for_idle_reclaim`, `child_alive_before_stop`, `OutlivingCommands` capacity eviction `had_expired()`, doc placement) → fixed and verified in Round 2 (**PASS**, `0 P0, 0 P1, 1 P2` devlog proofs).
  - **Codex / Claude Opus 5.5:** Round 1 (**PASS**, `0 P0, 0 P1, 5 P2`: turn-scoped clarification wording, doc comments, eligibility check before `take`, v1/v2 echo note, devlog sync) → all addressed and verified in Round 2 (**PASS**, `0 P0, 0 P1, 2 P2` secret-safety comment restored + devlog proofs).
- **Local Verification Commands (fresh run, exit `0`, `0` `.dSYM` bundles):**
  - `scripts/disk-preflight.sh` → `ok, 153 GB free`, `dev-machine-check: ok, kache 2.4.0`
  - `cargo fmt --all -- --check` → exit `0`
  - `cargo clippy -p goat2-engine-api -p goat2-host-kit -p goat2-engine-acp -p goat2-host-engines -p goat2-host-core --all-targets -- -D warnings` → exit `0`
  - `cargo test -p goat2-engine-api` → `103 + 3 + 7 + 2 + 3 + 6 = 124 passed, 0 failed`
  - `cargo test -p goat2-host-kit --lib idle_reclaim` → `9 passed, 0 failed`
  - `cargo test -p goat2-engine-acp --test antigravity_idle_resume` → `4 passed, 0 failed`
  - `cargo test -p goat2-engine-acp --test antigravity_resilience` → `7 passed, 0 failed`
  - `cargo test -p goat2-engine-acp --lib engine::idle_resume` → `2 passed, 0 failed`
  - `cargo test -p goat2-engine-acp --lib engine::outliving_tests` → `11 passed, 0 failed`
  - `cargo test -p goat2-engine-acp --lib mcp_over_acp::tests::dispose_stops_calls_in_flight_and_later_connects` → `1 passed, 0 failed`
  - `cargo test -p goat2-host-engines --lib on_launch_forwards_idle_reclaim_and_program_state` → `1 passed, 0 failed`
  - `cargo test -p goat2-host-core --lib core::idle_reclaim_tests` → `8 passed, 0 failed`
  - `pnpm check:ratchets` → exit `0` (`host-core-src-lines: 91398 / 91495`, `rust-production-unwrap-expect: 1943 / 1943`, 0 regressions)
  - `python3 scripts/check-layers.py --manifests` → `ok, 65 crates, 0 without a layer, 0 layer violations`
  - `node scripts/check-discipline.ts HEAD` → `discipline: 0 finding(s)`
  - Hard invariants vs base `5b77bd918e`: `crates/goat2-host-core/src/` net production lines `-3` (`<= 0`), largest touched Rust file `crates/goat2-engine-acp/src/engine/shared_rpc.rs` (`938` lines `< 1,000`), `apps/mobile/` `0` lines changed.
- `NOT RUN: cargo test --workspace` (scoped to the 5 touched Rust crates per fast-dev workflow; opt-in CI slices are not added per owner instruction `0 ci:*` labels).
- `NOT RUN: pnpm -r typecheck` / web / desktop / mobile tests & simulator builds (zero TypeScript, UI, or `apps/mobile/` files changed).

## Open Gaps
- **Upstream `agy` CLI:** Report upstream that `agy acp` injects `"stopped due to server restart"` unconditionally on `session/resume` even after clean idle shutdown with zero active subagents/background tasks (no external issue filed by this PR).
- **Follow-ups (out of scope for this slice):**
  - Provider program-update idle restarts (`crates/goat2-host-core/src/core/actor/handle.rs:342-352`) still use `stop_session` rather than `shutdown_for_idle_reclaim`.
  - Naming specific cancelled background commands on unclean restarts (GOAT 1 `RestartBackgroundNote.ts` parity).
