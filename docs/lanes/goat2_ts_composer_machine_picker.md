# goat2_ts_composer_machine_picker: choosing the new thread's machine from the composer

Owner request 2026-12-05. Base: origin/goat2 4e93ec4e9d. GOAT 1 reference: v1 `916b5ccc1b2`. TS-only lane (apps/web); no Rust
or contract change: the host already serves everything the picker needs (the fleet feed `subscribe_fleet` with each machine's
state, work counters and HostSample; `get_machine_new_thread_options` with a machine's projects, providers and Git projects;
`start_thread` with `machine`).

## GOAT 1 (916b5ccc1b2)

- The composer's context strip under the editor holds the Run on control: `BranchToolbarEnvironmentSelector.tsx:101-211`
  (draft) and the Run on group of `BranchToolbar.tsx:377-420` (RunContextSelector). Trigger: an xs composer control with the
  machine's icon and name, `aria-label="Run on"`, `data-composer-shortcut="composer.host"` (:124-147), tooltip
  `<machine> · <shortcut>` (:148-151).
- Shortcut `composer.host` = Mod+Shift+H (`packages/shared/src/keybindings.ts:269`); `composerShortcuts.ts:27` openControl
  focuses and clicks the trigger. `composer.cycleHost` exists without a default binding (`ChatView.tsx:2802-2811`).
- Rows: "Auto balance" when load balancing is on (:156-168), the machines with this project (`useLogicalProjectEnvironments.ts`:
  this device first, then by name, :66-69), then connected machines without it, each with how the project would get there
  (`runOnArrival.ts`: "Clone to <path>", "Copy over SSH", or a disabled reason such as "Not connected", :59-83), then "Add to
  another machine" (:200-207).
- No control while this device is the only machine (`BranchToolbar.logic.ts:68-74` shouldShowEnvironmentIndicator).
- Picking a machine retargets the draft to the same logical project on that machine (`ChatView.tsx:1148-1158`, 1241-1247).
- GOAT 1 has no search, status line or recent list in this control; the owner's brief asks for them, and GOAT 2's phone Fleet
  Switcher Sheet has them (`apps/mobile/src/features/fleet/fleetModel.ts`, 7e0539b9d5d).

## GOAT 2 before this lane (4e93ec4e9d)

`NewThreadMachinePicker.tsx` is a native `<select>` "Run on" in the new thread's tray under the composer (7f2bb10cf4). It lists
This machine and the online, non-cached remote machines only, by fleet order; no status, no search, no recents, no shortcut
(no button carries `composer.host`, so `ui-state/v1ShortcutsDispatch.ts:427` finds nothing), shown even with one machine.
Picking a remote machine loads its options (03fe494ad0) and resets the project to No project.

## Gaps

| # | Gap | Slice |
|---|---|---|
| 1 | Run on is a native select labelled "Run on <machine>", not GOAT 1's composer control with the machine's icon and name | S1 |
| 2 | Mod+Shift+H (composer.host) does nothing on a new thread; no tooltip with the shortcut | S1 |
| 3 | No search | S1 |
| 4 | No status: offline, switched off and update-needed machines are hidden; no busy (running, needs you, held) or health (pressure, disk) | S1 |
| 5 | No recent picks | S1 |
| 6 | Shown when this is the only machine (GOAT 1 shows no control) | S1 |
| 7 | New copy in 9 languages | S1 |
| 8 | A machine's projects are not shown in the list, and search does not find a machine by project | S2 |
| 9 | Picking a machine drops the chosen project instead of keeping the same project there (GOAT 1 logical project) | S2 |
| 10 | Machines without the project: Clone to / Copy over SSH / Add to another machine | not in this lane (no owner ask; host clone exists, recorded) |
| 11 | Auto balance (GOAT 1 load balancing setting) | not in this lane (GOAT 2 has no load-balancing setting) |

## Choices (follow GOAT 1 and the phone; no owner decision needed)

- Order: This machine first (GOAT 1 primary first), then machines that can take a thread, then the others, each by name.
- A machine that cannot take a thread (offline, switched off, update needed, needs attention, last known, feed reconnecting)
  stays listed and disabled with that reason, as GOAT 1 lists "Not connected" disabled.
- Status line words are the Fleet screen's (Online, Offline, Switched off, Update available, Needs attention, Last known,
  Reconnecting…, "{count} running"), plus Under load / Overloaded (HostSample pressure or disk level), Needs you: {count}
  (work.attention) and "{count} waiting to start" (admission.waiting).
- Recent: the last 5 picks (phone cap), kept in localStorage `goat2:new-thread-recent-machines:v1`, shown above the full list
  only when the list has more machines than Recent holds (with 6 or fewer machines Recent would repeat most of the list).
- Search: name, node id (phone) and project titles, case-insensitive.
- Projects per machine (S2): opening the list asks each machine that can take a thread for its projects with the existing
  `get_machine_new_thread_options` (at most 4 at once, each answer kept for a minute; the chosen machine's answer is reused);
  this machine's come from its projects feed. A row shows up to 3 names and "+N more", "No projects", or nothing when the
  machine did not answer. No host change: a fleet-wide project list would save the per-machine requests and can come later.
- Same project on another machine (S2): GOAT 1 retargets the draft to the same logical project (repository grouping key,
  `environment.ts:428-430`). GOAT 2 matches by that key and, for projects without an identity, by folder name (as
  `remoteProject.ts` matches remote threads); two equally good matches keep No project. An explicit workspace choice
  carries over (`retargetDraftWorkspace.ts:80-89`), a worktree base ref does not (refs belong to the old machine). Back on this
  machine, the same project wins over the one chosen before leaving.

## Slices

| Slice | What a person sees | Tests |
|---|---|---|
| S1 | Run on is a composer control (icon + machine name) that Mod+Shift+H opens; a searchable list with each machine's status, Recent picks, disabled unreachable machines; hidden with one machine | `NewThreadMachinePicker.browser.test.tsx` (red-first 3/3 at 4e93ec4e9d), `e2e/composer-machine-picker.spec.ts`. LANDED 945caa6fb4 (light check terra xhigh APPROVE 963790f7ae; P3 composer.cycleHost open) |
| S2 | Each row lists that machine's projects; search finds machines by project; picking a machine keeps the same project when it has it | screen test "lists each machine's projects…" (red at 9d4f911878), e2e asserts the hero stays on goat. LANDED 677145a6f6 (light check terra xhigh APPROVE 45104375ef, 3 P2) |
| S3 | S2 review P2s: the project carries over two quick machine switches; a late picker answer never replaces a newer one; at most 4 machines are asked at once across openings | `newThreadMachineRaces.test.ts` (3/4 red at 37b82111c3; the 4th guards No project) |

Open (P3, no default binding in GOAT 1): `composer.cycleHost` (`ChatView.tsx:2802-2811`) is not wired.

Screenshots (dev web build, `?fake=machine-picker`): `~/.cache/goat2/shots/goat2_ts_composer_machine_picker/` (before-*.png, after-*.png).
