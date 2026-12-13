# PRD Part 8: bot autonomy (Pool backpressure, gate scripts, H-35, team routines, Support Share)

## Goal
Ship PRD Part 8 in the upward host crates without growing `crates/goat2-host-core/src/`: bounded Pool
replication under the default-on `GOAT2_POOL`, 0-token `gate_script` pre-checks for scheduled tasks,
H-35 (silent worker recap, email trigger adapter), declarative team routines and a redacted Support
Share bundle.

## Baseline & Audit Evidence
- Base: `origin/goat2` merged at `2036efbefc` (2026-12-13); `GOAT2_POOL` was already on by default there.
- A-Gate (architecture) found the `host-core-src-lines` headroom, the `WsHost` approval-values gap and
  the 1000-line file ratchet; the build kept logic in `goat2-host-bot`, `goat2-host-scheduler`,
  `goat2-host-channels`, `goat2-host-diagnostics`, `goat2-host-ws` and `goat2-host-ports`.

## Decisions
- Pool: push fan-out bounded to 4 and inbound replicas to 8 (`pool_backpressure.rs`); fan-out drives
  in-flight pushes while it waits for a permit (round 1 found a deadlock with more than 4 desktops).
  Per-peer backoff applies only to a retryable refusal; an unreachable (sleeping) desktop is tried
  every step so failback stays immediate.
- `gate_script`: full-access only (create, update, peer and run time), own process group (Unix) or
  suspended spawn into a kill-on-close job (Windows), env allowlist, 16 KiB redacted output framed
  with a nonce. A failed gate or failed team routine is a terminal `InvalidRequest`, so a webhook
  delivery is finished instead of retried every second.
- Team routines: `team-routine:<id>` (`<dataDir>/team-routines/`) or inline
  `goat-team-routine/v1`; each step's run is a scheduled run through an `ActiveRunGuard` held until
  the run finishes (also after a step timeout) and through the durable `team:` request id check.
- Email trigger: webhook deliveries with `message/rfc822` or `x-goat-trigger: email` need the task's
  rule file `<dataDir>/email-triggers/<taskId>.toml|json` (fail closed), dedupe per task while the host
  runs. Webhook schedules are still `Unshipped::WebhookSchedule` on base, which acts as its switch.
- Discord voice rejoin was removed: base has no Discord voice connection to rejoin (Unwired = Unshipped).
- Schedule refusal helpers moved from host-core to `goat2-host-ports` `core::mcp_ops`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p8-bot-autonomy` | PRD-P8-BotAutonomy thread | Part 8 bot autonomy | `4ee180f976` (2026-12-13) |

## Verification Proofs
- `cargo test --lib` for goat2-host-diagnostics, -channels, -bot, -scheduler, -ws, -mcp, -ports, -cli: all pass.
- `cargo test -p goat2-host-mcp-dispatch --lib`: 555 passed, 2 failed
  (`screen::headless_browser_host_tests`, the tab request is refused as unavailable: needs a local
  headless browser; this branch touches only `mcp_ops/schedules.rs` there).
- RED->GREEN: `a_team_step_that_timed_out_stays_a_scheduled_run_until_it_finishes` fails with both
  guards disabled (`Ok(false)`) and passes with them; `bounded_fanout_respects_concurrency_cap...` hung
  before the fan-out fix and passes after; `replication_and_failback` failed with backoff on
  unreachable peers and passes after.
- `cargo clippy ... --all-targets -- -D warnings` on the 10 touched crates: pass. `cargo fmt --check`: pass.
- `node scripts/check-ratchets.ts`: pass (`host-core-src-lines` 91463 / 91495, net -31 vs base).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `check-layers.py --manifests`: ok.
- Dual C-Gate (codex xai/grok-4.7 and codex anthropic/claude-opus-5-5, xhigh), two rounds: all P0/P1 fixed.
- NOT RUN: Windows build (no Windows target on this Linux host), `cargo test --workspace`, web/mobile
  (no UI change).

## Fix forward (P2)
- Run the team DAG as a tracked background task instead of inside `dispatch_task_inner`.
- Resolve a team routine from the task prompt before gate or webhook text is appended.
- Neutralize context tags and CR/LF in the email and gate frames with the webhook template neutralizer.

