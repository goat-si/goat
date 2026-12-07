# Automatic updates: each item stands on its own (2026-12-07)

Every GOAT 2 host updates only itself, every 10 minutes while idle (crates/goat2-fleet/src/auto_update.rs,
crates/goat2-host-service/src/service/auto_update.rs). A round covers three kinds of item: provider CLIs,
OpenCodex, and the machine's own GOAT 2 server. This document records the audit after release
goat2-v0.1.0-nightly.20261207.2 reached no external machine on its own, and the rules the fix sets.

## P: what happened

With .2 published and every machine idle (0 running threads), six machines stayed on .1.

| Machine | Last round (auto-update.json) | Why the server did not move |
|---|---|---|
| lidge, mac-studio, macbookair, macbookpro2, macmini | waiting: "Waiting to read its OpenCodex Home's automatic-update settings" | An OpenCodex Child held its server until it found its Home and the Home ran the target server version (commit efa4d4af626, "hub-first server updates"). These Children found no Home row, so the server waited forever. |
| DESKTOP-7ITA50E (Windows) | waiting: "Could not check this machine: GOAT cannot tell how runtimes are installed on Windows yet" | The runtime probe always fails on Windows. Any error for this machine ended the round before the server row was read, so serverFeed stayed empty. |
| DESKTOP-7ITA50E, manual goat2-host update | installed, then "Service status failed: installed executable path is not canonical" | std::fs::canonicalize answers \\?\C:\..., and the scheduled task's command is C:\.... The comparison never matched, so no Windows service update could switch launchers or restart. |

The owner forced .2 onto all six machines by hand (goat2-host update --yes, 2026-12-07 12:0x KST). The five
macOS and Linux machines installed and restarted. Windows installed .2 into versions\ and kept running .1
because of the third row.

## A: audit

A read-only audit (terra, xhigh) of origin/goat2 834e92c5214 and outside research (Aside: Teleport agent
updates, Chrome Omaha, Fleet/fleetd, Watchtower, Tailscale) agree on one rule. A round coordinates independent
items, and one item waiting or failing never blocks another. Fail-closed applies only to an item with a real
version dependency.

GOAT 1 does the same. Its server update is a loop of its own per server, gated by that server's
automaticServerUpdates switch and whether it can replace itself (apps/server/src/cloud/autoUpdate.ts:70,104-150
@ origin/dev 98ff572b9c2). Home-first ordering applies to OpenCodex only (apps/server/src/hub/opencodexUpdatePlan.ts:90-94).

Findings, by severity:

1. P1. A Child's server waited for its Home (auto_update.rs home_runs, ItemKind::Server). No dependency
   exists: a Child's server talks to its Home over Pen like any other machine.
2. P1. A runtime probe error aborted the round, including the server and the confirmation of a replacement
   already started (service/auto_update.rs local_check).
3. P1. Windows service status and update compared a verbatim canonical path with the task's plain path
   (service/windows.rs managed_exe and its callers).
4. P2. The Update dialog disabled a Child's server switch while it followed its Home (AutoUpdateParts.tsx),
   although the host always reads the server switch from the machine itself.
5. Noted, unchanged. The scheduled task on DESKTOP-7ITA50E was registered by hand (no GOAT 2 description,
   RestartOnFailure 3). goat2-host's ownership check refuses any task it did not write, so that machine needs
   one goat2-host service install after the fix.

## B: the change

- crates/goat2-fleet: a Child's server never waits for its Home. Only OpenCodex compares against the Home's
  version. HomeView keeps the OpenCodex version only.
- service/auto_update.rs: a Child probes the whole fleet only when an OpenCodex update is due. When a Child
  cannot read its Home's switches, runtimes stay off and the round goes on for the server. The "Waiting to read
  ..." detail appears only when a runtime is actually held for that reason.
- service/auto_update.rs local_check: a failure in part of this machine's check is logged, and the rows that
  were read still update. A round with no row at all for this machine still waits and is never "up to date".
- service/task.rs, service/windows.rs: task commands are compared and written in their plain Win32 form
  (plain_windows_path, local drive paths only). Tasks written with either form keep passing the ownership
  check, and new tasks get the plain path a person reads in Task Scheduler.
- Update dialog: the server switch stays the machine's own on a Child, and the follow text names runtime updates.

## C: checks

- cargo test -p goat2-fleet auto_update, cargo test -p goat2-host-service (auto_update, task, windows).
- New tests: a_child_replaces_its_server_without_waiting_for_its_home, a_failing_runtime_probe_never_holds_back_the_server,
  the plain_windows_path cases in task.rs, and the dialog test for a Child's server switch.
- The Windows build and the real Task Scheduler path run on DESKTOP-7ITA50E after landing.

## D: after landing

- Re-register the DESKTOP-7ITA50E task with goat2-host service install from the installed release, so later
  rounds own it.
- Watch the next Nightly reach every machine without a manual update.
