# Update dialog: Pen members answer the update check themselves (#4264)

## Goal
The Update dialog never says a bare "<machine> did not answer in 30 s" for a machine that is reachable over Pen. A
member answers with what it already knows within seconds and its slow facts follow; a machine that cannot be
checked says why (older GOAT 2, slow relay, no Pen route, still checking), and one that cannot be updated from here
says to update it on that machine.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `6a58c05b5` (2026-12-07). No fix on goat2 or in open PRs (git log/grep for the
  symptom and the issue number, `gh pr list` over files touching the fleet updater or the dialog): observed.
- Reported (issue #4264): DESKTOP-7ITA50E, a Windows host on 0.1.0-nightly.20261207.3, reachable over the relay with 0
  running threads, showed "desktop-7ita50e did not answer in 30 s" and Retry did not help.
- Inferred from code at the baseline: the dialog sends one `fleet_update_check` to its own host
  (`apps/web/src/host/fleetUpdateProbe.ts`). That host checks every Pen member with POSIX `sh` scripts over
  `ssh <pen_proto>-<name>` (`crates/goat2-host-service/src/service/fleet_updater.rs` `LiveFleetBackend::probe_server`
  and `runtime_command`), with `ConnectTimeout=45` and a 45 s command bound, both above the 30 s per-machine bound
  (`FleetUpdaterConfig::per_host_timeout`). A Windows member has no `sh`, and the per-machine timeout became the
  bare "did not answer in 30 s".

## Decisions
- New mesh RPC `fleet_update_report` (capability `fleet.update_report/1`, full peers only, read-only): the member
  runs its own check of itself and answers within `report_within` (5 s): the full report when it is done, else its
  server rows with `checkingMore` while its runtime probe keeps running for the next ask
  (`FleetUpdater::member_report`).
- The asking host waits up to `member_wait` (20 s) for the report; beside it the SSH probe still runs on a member
  not known to be Windows (SSH is how updates are applied there), bounded by `member_ssh_budget` (24 s). SSH rows win
  when SSH works; otherwise the member's own rows show, with updates marked `update_on_machine`
  (`crates/goat2-host-service/src/service/fleet_member.rs`).
- A partial answer keeps the check going (`checking_more`) and is asked again on the next check, shown meanwhile.
- `FleetHostError.reason` (open enum `FleetHostErrorReason`: `host_too_old`, `relay_slow`, `no_answer`,
  `still_checking`, `unreachable`, `update_on_machine`); the dialog words each in 9 languages and keeps the host's
  English text as fallback.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_4264_update_dialog_timeout | #4264 lane | host, peer RPC, contracts, dialog | see the PR (2026-12-07) |

## Verification Proofs
- Red-first, two hosts over loopback Pen (`crates/goat2-host/tests/remote_dispatch_pen2/fleet_update_report.rs`):
  without the member reader wired, peer-a's check waited the 15 s soft budget with nothing from peer-b (failed);
  with it, it passes in about 2 s.
- Red-first dialog screen test (`apps/web/src/v1/seam/goat2/updates/UpdateEverythingDialog.reasons.test.tsx`): 3/3
  failed on the old dialog, 3/3 pass.
- `cargo test -p goat2-host-service fleet_member`: 7 passed.
- Review R1 (codex gpt-6.1-terra xhigh, local, before the PR): APPROVE, no P0/P1. Two P2s fixed forward with
  red-first tests (both failed without the fix): a member's report no longer replaces the check this machine's own
  applies read (`check_within(.., record: false)`), and when SSH reads a member's server but not its runtimes the
  member's own runtime rows show beside the SSH server row. Reviewer note on GOAT 1 (`916b5ccc1b2`
  `apps/web/src/components/sidebar/useUpdateEverything.ts:135`): v1 could update a connected remote server through its
  advertised update capability; this slice makes such rows say to update on that machine instead (open gap below).
- Touched crates' fmt/clippy/tests, `pnpm -r typecheck`, `pnpm check:ratchets`, `scripts/v1-lift.py --check` and
  `scripts/check-web-i18n.ts`: results in the PR body.
- NOT RUN: a live check against a real Windows member over the Pen relay (no Windows machine on this lane).

## Open Gaps
- Applying updates on a Windows member from another machine (a peer RPC apply) is not built: such rows say to update
  on that machine, and its own automatic updates keep running.
