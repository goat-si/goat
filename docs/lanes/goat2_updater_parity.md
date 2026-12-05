# goat2_updater_parity: automatic updates to GOAT 1 level

Owner report 2026-12-05 15:17 KST: (1) idle hosts did not update to `goat2-v0.1.0-nightly.20261205.1` (published
05:49 UTC); (2) the desktop app offered no update; (3) the rail Update button disappeared.
GOAT 1 reference: `goat-si/goat` at `916b5ccc1b2` (read with `git show`). Lane thread
`thr_18276a77f8e84689b93789d54e3cb2ee`.

## Was the loop in the build?

Yes. `e35f2c94d99` (automatic runtime and server updates), `b04e0e5d841` (desktop updater UX) and
`edd317d406f` (updater at the bottom of the rail) are ancestors of `goat2-v0.1.0-nightly.20261204.6`, `.7`, `.8`
and `.20261205.1` (`git merge-base --is-ancestor`). Bug 1 is not "shipped after .8".

## Host evidence (read-only, 2026-12-05)

- cc-13 (Linux container, PID 1 not systemd, no user bus, host `owner: service` started 02:21Z, idle):
  `~/.goat2/auto-update.json` last round 05:31:26Z `up_to_date`, no failures, nothing pending. Rounds read the feeds
  only hourly after an up-to-date round, so the release at 05:49 was not looked at before 06:31.
  Left untouched as an experiment: at 06:31:26Z its round staged `.20261205.1`, switched `~/.local/bin/goat2-host`
  and logged "No service is installed for this data directory"; at 06:44Z `pendingServer` was set and the `.8`
  process still ran: the same dead end as the five VMs below.
- cc-09 (same kind of VM): last round `failed` "Codex: still on 0.167.2", `failures {local:codex@0.174.0: 1}`,
  `notBeforeMs` +10 min, no server step: a failed runtime ends the round before the server and backs the whole
  machine off (fleet-update-ops lane, thr_2becc67a).
- cc-01/04/06/07/10: `failed` "GOAT 2 server: did not come back on …20261205.1 (still …20261204.8)"; cc-06
  `auto-update.log`: "Installed 20261205.1 … No service is installed for this data directory." The round staged the
  release and switched `~/.local/bin/goat2-host`, then nothing restarted the host: these VMs run the host from
  `keepalive.sh` (30 s `status` loop, starts the launcher with `serve` under setsid) or from nothing at all (on
  cc-01/02/04/06/08 no keepalive runs), never from systemd. `goat2-host update --yes` restarts only a registered
  service.
- cc-02, lidge, macbookair: `waiting` "Waiting to read its OpenCodex Home's automatic-update settings", `home`
  null: an OpenCodex Child that cannot find its Home updates nothing, not even its GOAT 2 server.
- DESKTOP-7ITA50E (Windows) updated: its host runs as the registered scheduled task, so `update --yes` restarts it,
  and its round had no failing runtime ahead of the server.
- This Mac's Nightly app: `~/.goat2/logs/desktop.log` has no update-check lines at all (checks are not logged); the
  app was on .8 from 00:12Z until a manual install at 05:55Z. With a 4 h poll after a 15 s startup check its next
  check would have been about 04:12Z + 4 h.

## Gap table (GOAT 1 @ 916b5ccc1b2 vs GOAT 2 @ aa838a1822c)

| Behaviour | GOAT 1 | GOAT 2 before this lane | Fix |
|---|---|---|---|
| Server update independent of provider CLIs | own loop, only `automaticServerUpdates` and the server's own target (`apps/server/src/cloud/autoUpdate.ts:104-216`) | runtimes first; any runtime failure skips the server (`crates/goat2-host-service/src/service/auto_update.rs:473`) and backs the whole machine off (`crates/goat2-fleet/src/auto_update.rs:222`) | server goes after runtimes whatever they did; backoff per failing target |
| Server update and OpenCodex roles | not related (`autoUpdate.ts`; OpenCodex order only in `hub/opencodexUpdatePlan.ts:93-99`) | a Child's server waits for its Home and stops when the Home is unreadable (`auto_update.rs:313`, `goat2-fleet auto_update.rs:130,200`) | the server follows this machine's own switch; OpenCodex keeps the Home order |
| Feed read cadence | check every 6 h, activate every 10 min (`autoUpdate.ts:29-30`); nightly rollout spread over 12 h (`autoUpdatePolicy.ts:79-90`) | runtimes and server read hourly after an up-to-date round (`auto_update.rs:552`, `CHECK_INTERVAL_MS` `goat2-fleet auto_update.rs:21`) | the server feed (one small cached HTTP read) is read every 10 min round; runtime probes stay hourly. Owner: idle machines update first, no rollout spread |
| Host without a service manager | client-launched SSH runtime replaced by a detached script that drains and stops it and launches the new one (`apps/server/src/cloud/sshRuntimeAutoUpdate.ts:604-665`, detached at `:283-322`) | `update --yes` switches the launcher and stops there (`crates/goat2-host-service/src/update.rs:1477-1482`) | the automatic replacement stops the verified service-owned host and starts the new one itself (a keepalive that wins the start is fine: one server per data dir) |
| Desktop: check cadence | 15 s after start, then every 4 h (`apps/desktop/src/updates/DesktopUpdates.ts:96-97,899-931`) | same (`apps/desktop/src/updates/DesktopUpdates.ts:37-38,233-235`) | unchanged |
| Desktop: check when something newer is seen | a connected host on a newer GOAT starts a check at once (`apps/web/src/components/sidebar/newerHostUpdateCheck.ts:7-30`, `.logic.ts:9-18`) | missing | lifted: a connected host, or this host's release feed, naming a newer version than the app starts one check |
| Desktop: check log | "checking for updates" with a reason (`DesktopUpdates.ts:394`) | none | log each check with its reason |
| Rail Update control | always shown in the desktop app, idle state checks for updates; shows the app's own available / downloading / downloaded / restart state and fleet updates (`apps/web/src/components/sidebar/SidebarUpdatePill.tsx:227-345,488`) | only fleet updates, hidden at 0 (`apps/web/src/v1/seam/components/ProviderUpdatesAction.tsx:78`); the app's own update only in Settings > About | shown in the desktop app in every state; counts the app's own update; idle click checks |

## Slices

1. Host (Rust, Desk A): rows 1-4. Red-first in `crates/goat2-host-service/src/service/auto_update_tests.rs`,
   `crates/goat2-fleet/src/auto_update/tests.rs` and the unmanaged restart in `update.rs`.
2. Web + desktop (TS, self-land): rows 6-8. Red-first screen tests.

Follow-up, not in these slices: Codex updates that "still" report the old version on cc VMs (the updater updates an
npm copy while the vendor installer's `~/.local/bin/codex` stays first on PATH).

## Status (2026-12-05)

- Web/desktop slice LANDED `b1a915b8c7c` (goat2_updater_parity_web@b8d0f041fe2, light check APPROVE). P2 fix forward:
  the rail can count the app twice if a host ever reports a selectable app row; opening the rail after a failed download
  starts a check that hides Retry; a newer version is marked checked before the check is accepted.
- Host slice on goat2_updater_parity: review rounds (gpt-6.1-terra xhigh) found and the lane fixed: the admission hold
  lapsing on a timer while the detached updater could still stop the server, a spawn failure skipping the previous-binary
  fallback, a server success cutting a runtime's backoff short. Final design: the updater has a 45 min deadline after
  which it never begins a stop or restart; the host reopens admission only once the updater's end is confirmed and the
  host is not stopping; no timer reopens it and the host never kills the updater (GOAT 1 kills only before its drain).
  Cost: an updater whose end cannot be confirmed keeps that host from starting new runs until it restarts.
- Rollout: hosts run their old updater until they are on a build with this slice; the fleet-update-ops lane updates
  this round by hand.
