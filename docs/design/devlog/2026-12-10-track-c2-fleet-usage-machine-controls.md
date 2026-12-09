# Track C-2 (Part 8): fleet usage on one host stream, machine scheduling controls in Settings › Machines

Branch `goat2_track-c2-fleet-usage-machine-controls` off `origin/goat2` `96ca4710a1`.

## Plan (P)

### 1. Usage page reads only `subscribe_fleet_usage`

Found: `apps/web/src/usage/UsageMode.tsx` already watches `subscribe_fleet_usage` (`useFleetUsageFeed`), but it
also opens one `watchMachineProviderState` stream per online remote machine and prefers those entries
(`usageSources.ts` `remoteFeeds`). Dropping the per-machine streams alone would break the "Likely the same account"
card (`fleetAccountQuota.ts` `likelySameAccountSignature` returns null for `entriesFrom: "fleetUsage"` because a
reading names no route or plan; e2e `apps/web/e2e/usage-fleet.spec.ts`).

Vertical change:

1. Contract `crates/goat2-contracts/src/usage.rs` `ProviderWireUsage`: one optional, lenient field `route`
   (`"native"` | `"custom"`: the instance sent to its own login or to a custom endpoint when the limits were read). An
   older host omits it; a value this build cannot read reads as absent (never drops the reading). Regenerate
   `packages/contracts-rs`. (The first draft also carried `plan`; dropped at A-gate, see below.)
2. Host `crates/goat2-host-engines/src/providers/usage.rs` `wire_usage_in`: fill both from the probe
   (`usage_account::route`). Peers carry it with no further change: `PeerProviderSummary.usage` is the
   same `ProviderWireUsage`, and `fleet_usage_machines` / core `fleet_usage` copy it whole.
3. Web `usageSources.ts`: `buildUsageSources` loses `remoteFeeds`; remote sources come from the fleet snapshot plus
   the fleet usage feed only. Feed status per remote machine: offline when its state is not online, refused with the
   host's message when the host refused the feed, loading until the first snapshot (or while reconnecting), live
   after. `lastSeenAt` comes from the fleet snapshot, else the fleet usage row, for offline machines too.
   `fleetAccountQuota.ts`: a fleet usage reading infers only on `route: "custom"` and compares as plan-less (an
   OpenCodex login names no plan); a native or route-less reading never infers one account.
4. `UsageMode.tsx`: remove the per-machine stream effect and `remoteFeeds` state (one ratchet-allowed effect
   fewer). Refresh still sends `refresh_providers` to online remote machines (a command, not a stream).
5. Fake host + e2e: `usage-fleet.spec.ts` serves the same scene through `serveFleetUsage` (with `route`), and
   asserts the page sent no per-machine `subscribe_providers` with a `machine`.

### 2. Settings › Machines: cordon / drain on the machine detail

Found: the Planned shells the brief names were removed in #4677 (`2f6f6a79e6`); `PLANNED` holds only activity and
file viewers, and `machine.connect` is live there (`PeerConnectButton`, `open_machine`). Cordon / uncordon / drain /
complete drain are live host paths (`machine.cordon`, ... over `POST /api/fleet/*`) wired only into Fleet
(`useFleetControlSync` -> `FleetScreen`). Settings › Machines has no way to take a machine out of scheduling.

Change: `MachineControls.tsx` gains `MachineSchedulingSection` ("New runs"): state line from the host-reported
drain state (`readHostDrainStates` over `useFleetControlSync`'s merged snapshot), and the actions of that state:
active -> Cordon, Drain; cordoned -> Uncordon, Drain; draining -> Finish drain, Cancel drain; drained -> Resume
scheduling. Each action awaits the host; an error shows the host's reason (`fleet.controls.errorMutation` /
`errorFinishDrain`); the state shown is the host's answer, never guessed. Hidden when the host has no HTTP control
surface (`useFleetControlSync` handlers undefined: fake host), so nothing unwired ships.

### 3. Ratchets

No new effect hooks net (UsageMode loses one). `unwired-stub-placeholders` / `unwired-seams` lowered only if the
measured count drops. `file-lines-over-1000` stays 0; `host-core-src-lines` untouched.

### Proof

Red-first: contract lenient read + round trip of `route`; host `fleet_work` integration assertion and `route` unit
test; web `usageSources.test.ts` (no `remoteFeeds`, offline machine keeps readings + `lastSeenAt`, statuses,
custom-route fleet readings infer one account, native or route-less ones do not), Settings › Machines test (actions
per state, reverse states, host error shown). Playwright Light/Dark screenshots of Usage and Settings › Machines.
(As built after the A-gate; the first draft also proved a `plan` field, since dropped.)

## Audit (A-gate, codex xai/grok-4.7 xhigh): BLOCK, 2 P1, both taken

1. `auth.label` is not a plan: Claude falls back to the organization name, Cursor to the API key name
   (`crates/goat2-engine-claude/src/probe.rs` `parse_auth_status`), and `ProviderWireUsage` reaches every peer and
   fleet usage client. Disposition: `plan` dropped from the contract; only the two-value `route` travels.
2. Fleet readings carry less than the provider list. Disposition: a selected remote machine shows its readings only,
   by design of the single host stream. Per field: plan badge on remote cards: none (no plan on readings). "Not set up"
   and quiet rows: from this machine's own list only; a remote provider without a reading is not listed, never shown as
   installed and ready (test `a selected remote machine shows its readings only`). Signed-in count on a selected
   remote: counts providers with a reading. Endpoint URL: not on the wire. Refusal: the host's refusal of the whole
   feed (or "update GOAT" when the host does not serve it) replaces the per-machine `subscribe_providers` refusal.
3. P2 taken: the scheduling section shows the state re-read from `GET /api/fleet/drain-state` after each change (a
   drain with nothing running lands on Drained) and the fallback notices Fleet shows. GOAT 1 has no Settings
   cordon or drain control (cordon is its MCP tool `host.cordon`), so this is no missed lift.

## Build

- `91e63f81f4` red: contract round trip of `route`, host `fleet_work` asserts `route: "native"` on the feed, four
  `usageSources.test.ts` cases, `usage-fleet.spec.ts` on `serveFleetUsage` + no per-machine `subscribe_providers`.
  All failed on behavior before the fix (contract: `route` null; host: `left: Null, right: "native"`; web: status
  `loading`, two cards; e2e: cc-08 card missing).
- `37d44fd0ee` fix, `73c4ea8f8f` A-gate revision (route only).
- `e96191193e` red: `MachineScheduling.test.tsx` mounts Settings > Machines with a host HTTP surface; failed with no
  section. `5079d6b9a9` fix: `MachineSchedulingSection` + `useFleetControlSync` on the Machines page, 6 strings x 9
  languages.
- `unwired-seams` baseline 303 -> 301 (two orphans already wired on base, locked).

## Check

- `cargo test -p goat2-contracts` (incl. generated), `-p goat2-host-engines --lib usage_account`, `-p goat2-fleet`,
  `-p goat2-host --test fleet_work the_fleet_usage_feed_lists`: pass.
- web `tsc --noEmit`; vitest `src/usage/` (26), `src/settings/machines/` + `MachinesSettingsPage.test.tsx` (44): pass.
- Playwright `usage-fleet`, `machines-scheduling` (Light/Dark captures), `machines-switched-off`: pass.
- `pnpm check:ratchets` (file-lines-over-1000 0/0, react-effect-hooks 169/169, unwired-stub-placeholders 38/38,
  host-core-src-lines untouched), `check:i18n` 0 missing, `v1-lift.py --check` 0 problems, `check-discipline` 0.
- Pre-existing, unrelated: `e2e/shared-topbar.spec.ts` (2) and `e2e/usage.spec.ts` (2) fail the same way on base
  `96ca4710a1` with this branch's web changes reverted.

NOT RUN: full `cargo test --workspace`; cross-platform full CI (batch-only by policy); a real two-host Pen 2 run of the
fleet usage feed with `route` from an updated peer.

## C-gate (codex xai/grok-4.7 xhigh): PASS, no P0/P1

P2s fixed before the PR opened: the scheduling section is keyed by node and refuses a second change while one is in
flight (a pending change never spills onto another machine, a double click posts once); it offers no action until the
host's first `GET /api/fleet/drain-state` answer (`FleetControlSyncResult.drainStatesKnown`). Tests added for a failed
read, a double click, and a drain with nothing running landing on Drained.

Known limit (P2, fix forward): Refresh on the Usage page asks remote machines to re-read their providers, and the new
readings arrive with their next status read (every 15 s while the machine has interest), so remote numbers can lag one
status interval after Refresh. Before this change the per-machine stream showed them at once.
