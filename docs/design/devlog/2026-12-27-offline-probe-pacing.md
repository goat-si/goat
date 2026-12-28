# Offline probe pacing: a missed return could take almost two waits

**Status:** fixed on `goat2_offline_probe_pacing`. Not part of v0.1.0 (frozen at `9089167fca00`).

## Symptom

`offline_snapshot_fast_fails_arms_gate_and_preserves_unannounced_learner_recovery` failed twice on 2026-12-27
in `lane=full` (runs 52054265959 and 52072499683), both times with `took 22.202s` against a limit of 20 s. The test
runs on paused time, so machine load does not change the number.

## Cause

Two waits of up to 15 s ran one after the other for a peer the Pen snapshot marks offline (#7447).

- `PeerDirectory` lets one probe through per 15 s and refuses the dials in between.
- `Gate` waits 11.25 to 15 s after a failed dial (15 s less a random quarter).

When the gate's wait ended before the 15 s, the dial was refused without reaching Pen. That refusal counted as a failed
dial, so the gate waited again. The next real probe then came up to about 30 s after the last one.

## Fix

A dial refused inside the probe interval is a `LocalRefusal`: this machine did not dial, so it says nothing about the
peer. The gate keeps the wait of the last real probe and does not start a new one. The probe interval stays 15 s.
`DialTarget::ready` holds the rule, and the product dialer and the test both use it.

## Measured (macOS arm64, paused time)

| Form | Test runs | Failed | Recovery | Probes in 120 s |
|---|---:|---:|---|---|
| Before, return after 120 s | 200 | 16 | 2.2 to 26.2 s | 5 to 8 |
| Probe interval 11 s (not chosen) | 200 | 0 | 2.2 to 14.2 s | 8 to 9 |
| `LocalRefusal` (chosen) | 200 | 0 | 6.2 s | 8 |

The test now lets the learner return at every second of a probe interval. With the old rule it failed 20 of 20 runs, the
longest recovery seen was 29.2 s. With the fix it passed 100 of 100.

An interval of 11 s depends on the size of the gate's random part, and a refusal could still start a long wait once
when an outage passes 20 s. That is why it was not chosen.

## Limits of the fix

- The test's dials to an absent peer fail at once. A real probe can hang up to the 8 s dial limit. If the learner
  returns just after such a probe began, the gate waits up to 15 s from its end, so the next probe can come about 23 s
  after the return, plus the replication delay. This was so before the change too and is still open.
- While the peer is offline, each paced call now starts a short task that looks the peer up and is refused, where the
  gate stopped most of them before. Pen is still dialled at most once per 15 s. The cost was read from the source, not measured.

An independent review found no P0 or P1. Both limits come from it.

## Effect on people

Only when a machine comes back and its online notice is missed. An announced return was and is immediate. Read from the
source, not measured on real machines.

NOT RUN: two real machines over Pen, Linux and Windows runs of the changed test.
