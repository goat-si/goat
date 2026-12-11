# Slack bridge hardening

## Goal
A Slack reconfiguration that is refused for bad input leaves the running bridge up.

## Baseline & Audit Evidence
Baseline `907259c81e` (goat2, 2026-12-12). Inferred from reading code, confirmed by a red test:

1. `crates/goat2-host-core/src/channels/slack_runtime/command.rs` Configure stopped the bridge before
   `configure_connection` checked the request, so an invalid change (for example a malformed user token) left
   Slack down (P2).
2. `crates/goat2-host-channels/src/slack/auth.rs` `redeem_link_code` matches link codes by connection only; a
   workspace change keeps unconsumed codes, so a code issued for the old workspace links a user of the new one
   (P1, red test `workspace_change_invalidates_outstanding_link_codes` failed). Not fixed here, see Open Gaps.

Checked and already correct: the socket handles the server's disconnect message, and reconnects use jittered
exponential backoff (`sidecar.rs`).

## Decisions
- Configure first runs the side-effect-free checks (`validate_configure_request`: connection id, bot bindings,
  user token, tool opt-ins); a refused request returns before the bridge is touched. An accepted request keeps
  the original order (stop, then save), because `configure_connection` writes secrets and the live map before
  it can still fail (review round 1).
- Revoking link codes on a workspace change was tried and dropped in review: the revocation was not atomic with
  the switch, and a concurrent issuance could insert a code after it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_slack-bridge-hardening | OAuth sweep (PR-012) | finding 1 | see PR |

## Verification Proofs
- RED: `cargo test -p goat2-host-core --lib invalid_reconfigure_keeps_running_bridge` (the bridge was stopped
  once).
- GREEN: `cargo test -p goat2-host-core --lib slack_runtime` (36 passed); `cargo test -p goat2-host-channels`
  (149 passed); `cargo clippy -p goat2-host-channels -p goat2-host-core --all-targets --no-deps -- -D warnings`
  clean (`--no-deps`: `goat2-host-kit` fails a lint on this baseline); `cargo fmt`; `python3
  scripts/check-layers.py --manifests`; `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: the full `goat2-host-core` test suite (machine under memory pressure from other lanes).

## Open Gaps
- P1: bind each link code to the workspace it was issued for (a `team_id` column on `slack_link_codes`, set at
  issue time, matched on redemption; codes without one are refused). Needs a SQLite schema migration.
- P2 (review): a concurrent TestPing can write the old verified workspace back after a Configure switched it.
- P2: a configure that fails after its first secret write leaves partial settings with the bridge stopped.
- P3: the Socket Mode read loop has no idle deadline for a silently dead socket.
