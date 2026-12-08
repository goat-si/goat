# Fleet updater: Pen Hub selection and ghost desktop rows

## Goal
"Update all" in Fleet updates every Child server once this machine's server is current. A remote
machine that runs OpenCodex Home or reports a desktop app no longer counts as the GOAT server Hub, a
stale unopened `.app` no longer blocks Child servers, and a headless service host no longer reports
a desktop app it does not run.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `bbf3556e761`. Inferred from reading code at that commit:

- `crates/goat2-host-service/src/service/fleet_updater.rs` (server apply step 1) put every host with
  an OpenCodex Home runtime or a DesktopApp row into the server Hub set, so an outdated remote
  desktop row made sibling Child servers skip with a Pen protocol reason.
- `crates/goat2-host-service/src/service/fleet_updater/entries.rs` `child_server_hub_block_reason`
  compared every Hub row, the read-only DesktopApp row included, against the Child target.
- `crates/goat2-host-service/src/service/fleet_updater/live_backend_ops.rs` reported a DesktopApp row
  whenever the channel `.app` bundle existed on disk, also on a `GOAT2_HOST_OWNER=service` host.

## Decisions
- Server Hub = the local host only (`is_local`). OpenCodex Home-before-Child ordering stays in the
  runtime steps and is unchanged.
- The Pen compatibility gate reads the Hub's HostServer row; DesktopApp rows count only when the Hub
  has no HostServer row.
- `HostOptions.host_owner` (default App; `server.rs` sets it from the parsed config) decides whether
  the fleet backend probes the on-disk bundle. `GOAT_DESKTOP_APP_VERSION` still reports a row.
- Backend-only: the web Fleet page renders the corrected rows unchanged.
- Review round 1 (Codex gpt-6.1-terra xhigh, 2026-12-09): PASS, no P0/P1. Fixed forward: P2, an
  apply of a remote server reused a cached check filtered to remote hosts and skipped it for a
  missing Hub, so that apply now refreshes the check when the cache has no local server row; P3, the
  service-owner test now follows `GOAT_DESKTOP_APP_VERSION` from its own process.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_fleet_updater_pen_hub` | FIX-FLEET-UPDATER-HUB | fleet updater Hub/Pen gate, service-owner desktop row | see PR (2026-12-09) |

## Verification Proofs
Observed 2026-12-09 on the branch head:

- Five new regression tests (`fleet_updater::tests`, `fleet_member::apply_tests`) fail with the three
  fixes reverted (0 passed, 5 failed) and pass with them (5 passed). The review-round P2 test
  (`remote_server_apply_after_remote_filtered_check_reads_current_local_hub`) fails without its fix
  (cc-01 skipped: Hub server status unavailable) and passes with it.
- `cargo test -p goat2-host-service -p goat2-host-core --locked`, `cargo clippy ... -D warnings`,
  `cargo fmt --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass
  (results in the PR body). Core worktree safety tests need `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` unset
  when run inside a live GOAT host, which sets it for its agents.

NOT RUN: live fleet apply against real remote machines; full `ci.yml lane=full`.

## Open Gaps
- P3: core tests that expect the setup-script digest default inherit the parent host's
  `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST`; scrubbing it in that test would make it hermetic.
