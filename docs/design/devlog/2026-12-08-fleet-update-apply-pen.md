# Update dialog: apply updates on Windows and non-SSH Pen members over Pen

## Goal
`fleet_update_check` already reads Pen members' own reports over `/mesh/rpc` (#4264), but `fleet_update_apply` reached a
remote machine only over SSH with POSIX `sh -c`, so every Windows member (and any member SSH cannot reach) showed
`update_on_machine`. A member that applies its own updates over Pen is now updated from any machine's Update dialog,
Windows included; an older member keeps today's behavior.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `1f57e7bbd9` (2026-12-08).
- Inferred from code at the baseline: `fleet_member.rs` `answered()` set `selectable = false`,
  `reason = update_on_machine` on every member row not reached over SSH; `live_backend.rs` `runtime_command` refused a
  remote Windows target.
- Inferred from code at the baseline: the local `local:server` apply ran `goat2-host update --yes` (a bare PATH lookup)
  as a child of the host with `kill_on_drop`. That child restarts the service that owns its parent: systemd
  `KillMode=mixed`, launchd's process group and the Windows scheduled task's job end it mid-update (launchers not
  switched) and the host never answers the apply. On Windows `goat2-host` is often not on PATH. A member asked over Pen
  to update its server would never answer.

## Decisions
- New mesh RPC `fleet_update_apply` (capability `fleet.update_apply/1`, `RemoteUpdate`: full peers only, re-checked in
  the handler; mutating, so a closing stream never aborts it). The member applies only its own rows (`local:...`); any
  other id is refused, even one its own check knows, so an asker never reaches a third machine through it. One apply
  at a time on a member (`apply_flight`, a second is refused).
- A member that advertises it keeps its own `selectable`/`reason` (its desktop app row stays non-selectable), no
  `update_on_machine` error, and is not probed over SSH again once known (`PeerMemberReader` remembers it).
- The coordinator sends each such member its rows in one request (`fleet_updater/members.rs`) and keys the answer
  back (`<target.id>:...`, `target.host`). Fleet order holds: members with a Hub server (or none) go with the Hubs, a
  child server after them (gated as any child server), an OpenCodex Child row after every Home (skipped when a Home
  failed). Not run, lost and missing rows each say what happened.
- A server update that restarts later (this machine's own, or one a member applied itself) does not count as a Hub
  on its new version: updatable child servers in the same apply are skipped with "update again once it is back".
- `local:server`: `<current_exe> update --stage-only` (download and verification, reported as Failed when it fails),
  then, as the apply's last step, the detached updater automatic updates use (own systemd unit / process group /
  Windows `CREATE_BREAKAWAY_FROM_JOB`) with `--base-url` and `--go-file`. It switches or restarts nothing until the
  host writes the go file 15 s after the apply returned (the answer is handed to its writer then; `/mesh/rpc` writes
  are bounded at 10 s); bounded at 120 s if the host never writes it.
- One server updater per machine, the Update dialog's or automatic updates' (`auto_update::SERVER_UPDATER` claim),
  released only on a confirmed end; while claimed no server or runtime update starts here.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat_fleet_update_apply_pen | fleet update apply lane | peer RPC, host service, host core, tests | see the PR (2026-12-08) |

## Verification Proofs
- Red first: with the member pass-through disabled (`applies_itself = false`), 5 of 6 new
  `fleet_member_apply_tests` failed and the older-member test passed (observed).
- See the PR description for the commands run on the final head, their results and the `NOT RUN:` line.

## Residuals
- An apply row says Updated once the release is verified and staged and its restart has started; the dialog's next
  check shows the version that runs (the contracts have no pending status). Fix forward.
