# Issue #5517: remote SSH bootstrap, service install, idle new peers, headless provider list

## Goal
A macOS machine added over SSH and joined over Pen 2 ends up installed, running as a service, shown live in the
fleet as it joins, and answering `provider list` promptly, with every failure naming its real cause
(GitHub issue #5517, reported against `goat2-v0.1.0-nightly.20261212.2`, commit `1733317a5609`).

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `c8b181537517` (2026-12-12).

1. `ssh.host_add` stopped at `health_wait` with "timed out after 0s" and an empty `versions/`.
   - Observed now: the installer given the rewritten GitHub base and no version fetches `<base>/latest`, gets 404,
     exits 1 and leaves `~/.local/share/goat2-host/versions` created and empty (local run in a scratch HOME). That
     part is fixed on goat2 by #5470 (`47a447e99c`), which the reported build lacks.
   - Inferred from reading code: `wait_for_remote_health` (`crates/goat2-host-service/src/ssh/host_prepare/remote.rs`
     @ `c8b181537517`) gave the attempt started as the wait ran out `remaining.max(100ms)`; SSH cannot connect in
     100 ms, the timeout replaced the earlier checks' reason, and `as_secs()` printed it as "0s".
   - Inferred: an installer that exits 0 without installing was only noticed later (service step or health wait),
     never at the install step with the installer's own output.
2. `goat2 service install` copied a version into itself (`os error 63`) and printed `-` placeholders.
   - Inferred: `stable_install::Layout::prepare` stages into `<prefix>/current/.<label>.next.<id>`; with
     `current -> versions/<v>` that is inside the source, so `copy_tree` recursed until the name was too long.
   - Inferred: `goat2-host service` reports `manager`, `name`, `running`, `server`; the `goat2` formatter read
     `platform`, `label`, `unitPath`, `hostRunning` (`crates/goat2-host-cli/src/cli/output.rs`).
3. A newly joined peer read `link.phase: idle`, `cached: true` ("last known", not pickable in Run on).
   - Inferred: `fleet_rows` set `cached` for every unlinked row with any status, even when Pen saw it online and its
     host answered the 15 s unlinked probe; links are interest-driven by design (Client-Gated Star), so an idle new
     member never gets one. A new binding also waited up to one probe interval for its first status.
   - Inferred: Pen names are 1-32 of `a-z 0-9 - _ .` (`pen/internal/ident/ident.go` ValidName); `goat2 connect join
     --name "Mac mini"` passed the text through and Pen answered only `invalid name "Mac mini"`.
4. `goat2 provider list` hung on a headless host; remote `provider.list` said `peer_unreachable`.
   - Inferred: the providers feed publishes nothing until every first probe finished (`ProviderList` stays `None`);
     one check that never ends left the CLI waiting until its 30 s bound, and the remote handler's 30 s
     `FIRST_LIST_WAIT` met the caller's 30 s peer RPC deadline.
   - Inferred: `ui_remote_machine_rpc` mapped any post-send failure of a read, a timeout included, to
     `remote_unreachable` ("is offline or unreachable"), which MCP maps to `peer_unreachable`.
   - Inferred: `build_peer_host_status` reads `current_providers()`, `None` on a host nobody subscribed to, so
     `host.status { host }` left `providers` out.
   - Not reproduced: the exact in-process wait on the reporter's Mac (no child process was stuck there).

## Decisions
- Health checks get at least 5 s (`MIN_HEALTH_ATTEMPT`); timeouts under a second print in ms.
- The POSIX install command checks that the launcher runs `version` after the installer exits 0 (exit 70 otherwise);
  a health check that finds no goat2-host at all stops the wait at once.
- A `current` link into `versions/` or the source is replaced by a real folder (only the link goes); a link elsewhere
  is followed; staging inside the source is refused.
- `goat2 service` fills the fields from the host's report (platform from `manager`, label from `name`, unit path,
  host state from `server`); uninstall says whether the unit file existed and is gone.
- An unlinked row is live (not `cached`) while Pen sees it online and its own status is under 45 s old; a newly bound
  member's status is read at once, only while someone observes the host. No card link is opened for it.
- Join names become Pen names (`Mac mini` -> `mac-mini`); a name with nothing usable is refused with the rule.
- The initial provider probe answers like `refresh_providers`: first list within `refresh_answer_within` (10 s), a
  hanging check shown as "The status check timed out." until its result lands.
- A read that reached a connected machine and timed out is `timeout` ("<name> is reachable but did not answer
  within Ns"); a dropped stream stays `remote_unreachable`.
- `build_peer_host_status` starts the initial provider checks on a host that has none yet.
- Pre-PR reviews (Opus 5.5 via Aside on a second Mac; grok-4.7 xhigh), both "No P0/P1" on `f0263a35e610`. Follow-ups
  taken: stable copies and swap journals behind a replaced `current` link move into the real folder in one swap
  (a registered `current/<label>/goat2-host` keeps resolving) and a link that does not resolve is refused; the
  install check accepts only `~/.local/bin/goat2-host`; `providers_ready` waits within its bound for a list whose
  checks are all in (a slow check still lands for agent callers) and the remote providers read waits 20 s, under
  the caller's 30 s RPC bound; the initial probe falls back to an unbounded refresh when the state stays busy; the
  unanswered-read test proves its request reached the peer.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/5517-remote-bootstrap` | #5517 fix thread | all four bugs | see the PR (2026-12-12) |

## Verification Proofs
Observed on macOS arm64 (2026-12-12), branch `fix/5517-remote-bootstrap`:
- RED at `46602f76d7` with only the fix lines reverted (tests kept): 4 failed in goat2-host-service (incl.
  "File name too long (os error 63)" and "ssh command on 'macmini' timed out after 100ms"), 2 in goat2-host-cli, 2 in
  goat2-host-mesh, 2 in goat2-host-core. GREEN with the fix.
- `cargo test --locked --no-fail-fast` on goat2-host-service (631 passed), goat2-host-engines (188), goat2-host-mesh
  (286; `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` skipped: it also hangs on `7df4a53066`),
  goat2-host-ports (239), goat2-host-core (809 passed; `scheduled_tasks::cadence_tests::ticker_loop_backs_off...`
  failed once under full-suite load, 5/5 passed alone), goat2-host-cli (90 passed;
  `config_keys_lists_all_31_settings_offline` fails the same on `7df4a53066`: 53 keys, test expects 50).
- `cargo clippy --locked --all-targets -- -D warnings` on the six crates: exit 0. `cargo fmt --all --check`: ok.
- `cargo test --locked -p goat2-host --test remote_panels --test remote_provider_flows --test remote_settings --test
  remote_settings_mcp`: 34 + 6 + 14 + 8 passed.
  `node scripts/check-discipline.ts origin/goat2`: 0 findings. `pnpm check:ratchets`: exit 0.
- NOT RUN: a live ssh.host_add, launchd service install and Pen 2 join against a real second Mac.

## Open Gaps
- The reporter's headless Mac was not available here: the fix bounds the first list whatever the hanging check is,
  but which check hung there is not known. Next step: on a headless Mac, `goat2 --json provider list` must answer
  within about 10 s and name the slow provider's row.
