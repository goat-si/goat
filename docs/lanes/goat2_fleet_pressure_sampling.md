# Fleet pressure sampling and admission — overnight lane, 2026-12-05/06

**Owner decision:** keep the new all-run pressure hold and adaptive cadence off by default.
The opt-in is `GOAT2_ADAPTIVE_PRESSURE_SAMPLING=1`. Unset, including on a host with old settings,
retains the existing sustained-pressure policy and single-start throttle. The overnight work does
not authorize enabling the switch by default.

## Delivery ledger

| Work | Branch/head | Disposition at wind-down |
|---|---|---|
| Adaptive resource timer and Linux PSI/cgroup wakeups | `goat2_fleet_pressure_sampling@e462702d4`, `goat2_fleet_pressure_linux_events@95eadff98` | Landed together at `6ddd159fdaee5e04db09ca69bac5b49d4c1bcee4` in train 37. Coordinator accepted the 293-unit sharded macOS gate. |
| macOS/Windows events, independent disk reads, volume identity, pre-start checks | `goat2_fleet_pressure_disk@279880bca5a57b9a16050cff39b6628c608da803` | Landed as one squash at `6c85f16cc2a52022357c223d2b522532c135843c` in train 44, integration tip `5005151a1e2`. Includes native watcher top `fe5864a62`, the separately approved two-file domain split `9eb5fbe89` and the disk admission remainder `b514111f3`. |
| First critical observation holds new runs; release after 90 s of observed health, per source and volume | `goat2_fleet_pressure_critical@53716b72f38ae173c3eaf48288b9d75d135139b6` | READY, default **OFF**. Refreshed from approved head `12e727443` onto train 44 (`5005151a1`) as `6b7d9377c2f` for train 45; its React effect-budget bounce was corrected for train 46. Independent merge verification confirmed that the only conflict resolution removed markers around the Darwin thermal reader. Do not use withdrawn `30b5c6371`. |
| Level/bucket-only publication and native event availability fallback | `goat2_fleet_pressure_publication@043b2fd35262b37a8ed10484761be152cf05d67e` | **Open, unlanded.** Pushed for review and measurement before wind-down. No READY or landing requested. |
| Q16 owner-editable per-OS thresholds and Settings UI | Research only | **Open.** No host settings or UI for editing these thresholds shipped in this lane. |

For the disk remainder, two review rounds found real data-loss cases. A full table of
elevated volumes discarded a seventeenth critical run volume. After that correction, a
failed read through one alias could supersede a successful critical read through another
alias of the same volume. The second regression observed a stale 500 GiB instead of the
measured 1 GiB. The owner approved a standalone measurement/domain split and a narrow
fix-forward. The corrected remainder retains independently held pressure per volume and
sequences **valid** observations. The final integration merge kept both worktree-restore
and disk-retry state. The actor rechecks cold starts that waited for a process slot as well
as warm and resumed-session new turns. A parked, already-running turn can reacquire its slot.

For critical admission, review caught an opt-in bypass at disk-table saturation. Both
the global hold and the published hard-hold marker now respect the switch. An opted-in
queued thread shows the triggering resource and the healthy interval required to start.
ThreadColumn and BotChat select the thread's own machine, use its waiting-thread IDs and
typed optional `HostPressure.hardHold`, and clear the banner on release. An older host
can omit the field. A missing or stale reading cannot prove recovery.

## Verification

- On Linux at the reviewed disk remainder `b514111f3`, the fleet, host-kit and host-core
  suites passed 82, 76 and 912 tests respectively. Admission passed 19, Rust seam contracts
  passed 5, and Clippy, formatting and ratchets passed. Two unrelated host-core smoke
  tests were ignored (authenticated GitHub PR watch and external herdr-core binary).
  Native macOS and Windows tests exercised real volume identity. After the train-42
  merge, Windows pressure tests passed 24/24 and host-core compiled.
- On the opt-in admission head `12e727443`, Linux passed 924 host-core tests (two
  unrelated ignored), 89 host-kit, 24 admission, 5 Rust seam, 6 generated contract and
  10 host-status tests. The two web test files passed all 10 cases, including a real
  ThreadColumn with the hard-hold notice. Workspace TypeScript checks, formatting,
  scoped Clippy and ratchets passed. On the Mac mini the two saturated-volume OFF/ON
  tests, 22 disk integration tests and 24 admission tests passed. Native Foundation
  thermal state at rest was 0 and the product returned `Some(false)`.
- On the refreshed critical head `6b7d9377c2f`, Mac admission passed 24/24, saturated-disk
  OFF/ON passed 2/2 and generated contracts passed 6/6. Linux passed formatting,
  generated contracts (6), host-status contracts (10), queued-thread UI tests (10) and
  web typecheck. These are the checks for the train 45 handoff.
- Train 45 stopped in the cheap gate before Rust ran. On train 46 base `ad15081e6da`,
  the banner subscription reproduced 195 effects against the 194 ceiling. At `53716b72f`
  it uses React’s external-store subscription, and the unchanged ratchet passes at 194/194.
  All 11 focused queued-thread and banner tests and the web typecheck passed. Independent
  light review approved this two-file correction. Desk B received the refreshed READY.
- On the **unlanded** publication head `043b2fd35`, Linux passed 929 host-core tests
  (two unrelated ignored), 90 host-kit, 24 admission and 5 Rust seam tests, plus
  formatting, scoped Clippy and ratchets. Tests check that in-bucket raw data stays
  current, cause/bucket changes wake subscribers and independent host-status notices
  still wake their consumers. Native Mac and Windows watcher gates passed on the
  source-coverage change. No real thermal or memory pressure was induced on shared hosts.

## Measurements

On cc-10 two 275 s runs of the same staged host binary counted actual opens of
`/proc/pressure/memory` in a private PID/mount namespace. Fixed cadence produced
10 reads; idle adaptive cadence produced 3 (at approximately 0, 125 and 250 s).
Separately, in 325 s of idle observation, the pre-split adaptive host performed three
successful disk-capacity reads on its data directory. The disk-split host performed two.
The observer counted path- and fd-based statvfs calls on the test directory only.

The Linux whole-host comparison used the **same** publication-candidate dev binary
for both modes, a private loopback namespace, clean HOME/data, no active runs, 30 s
warm-up and 300 s per measurement. CPU was obtained from per-thread scheduler runtime;
reactor activity was measured in separate interposed epoll runs.

| Linux metric | Switch absent | Switch on |
|---|---:|---:|
| Process CPU seconds per 300 s | 1.1160 | 1.1529 |
| Percent of one core | 0.3720% | 0.3843% |
| Context switches/s | 63.48 | 64.01 |
| Reactor returns taking at least 1 ms/s | 39.70 | 39.64 |

**No demonstrated whole-host CPU or wakeup improvement.** The direct sampler count
fell. The small whole-host differences above come from one observation per mode.
Context switches and elapsed epoll returns are proxies; direct Linux kernel wakeup
tracing was unavailable under the existing permissions.

The MacBook Air dev-profile control on AC recorded 0.4889 CPU seconds, 5,912 interrupt
wakeups and 3,087 package-idle wakeups in 120.02 s. CPU ticks were converted using
the measured Mach timebase (125/3 ns per tick). The matched candidate could not be
delivered to that Air after its trusted relay went offline. A separate same-binary
OFF/ON run on the Mac mini recorded zero process counter deltas in all eight post-warmup
windows despite a successful nonzero startup-counter sanity check. System CPU varied
from 24% to 41%. This comparison is inconclusive; it cannot demonstrate lower wakeups
or zero host activity. The Air and mini figures must not be combined into a before/after claim.

## Open items and handoff

1. Keep publication/fallback unlanded per the wind-down instruction. Review fix-forwards
   before resuming: preserve first-resource readiness without a missed cold-status wake,
   distinguish failed Linux cgroup discovery from complete coverage, and prefer mounts
   exposing constrained ancestors when a broad mount and a leaf bind mount coexist.
   Expand independent-descriptor and failure coverage. The reviewed publication candidate
   uses 5-point CPU/memory buckets, quarter-core load and 1 GiB disk buckets.
2. **No default-flip branch was prepared or landed.** Revisit the evidence with the
   owner first; any proposed flip must be a separate small branch for their decision.
3. Q16 should use the v1 provenance at `916b5ccc1b2`:
   `packages/contracts/src/hostPressure.ts:61–128` defines optional fields and defaults;
   `apps/server/src/fleet/pressure/HostPressureMonitor.ts:123–157,241–310` tracks volume
   changes, demand and disk watchers. For v2, preserve common load/CPU/disk and timing
   defaults and extend the relevant profiles with macOS swap (16/128 MiB/s), Linux
   PSI (some avg60 10%, full avg10 20%) and Windows commit (90/97%). Keep the rollout
   switch independent from settings writes. Validate a merged patch under the write
   lock, preserve other OS fields, enforce owner-only updates and make old-host support
   explicit in the per-machine Settings UI. Verify save, reload, validation and live
   application through the actual client. Do the Rust contract/host and TS UI slices separately.
4. Remain reachable for Desk B's critical landing or any requested corrections. Keep the active
   checkout until that handoff is complete; sweep it and lane scratch when the lane closes.
