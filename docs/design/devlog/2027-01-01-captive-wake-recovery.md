# Android reconnect on captive Wi-Fi

## Baseline and plan

PR #8279 at `76df46533d7d6c03b2d77a01c3a36c305be25a01`.
The second review traced an offline latch to
`apps/mobile-android/app/src/main/java/si/goat/mobile/app/PenRoamingRecoveryCoordinator.kt:51-68,123-130`.
The coordinator clears loss state when the replacement network appears. A captive fingerprint can then
cancel the only pending callback that lets the client dial a reachable local host.
The v1 fixture at `916b5ccc1b2:apps/mobile/scripts/fixtures/NetworkModuleRegression.swift:71-76`
checks basic path connectivity and has no Pen recovery state to reuse.

## Decisions

Keep loss confirmation active through the serialized availability decision. Reuse the generation check
and effect mutex so that a newer loss invalidates queued work and an in-flight loss finishes first.
On captive Wi-Fi deliver only the online callback after a confirmed loss. A brief handover stays silent,
and validation can still schedule full roaming recovery. The existing client clears its offline flag
before checking for a path change in `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveGoatCoreClient.kt:742-749`.
No wire, host, iOS or stored state changes are needed.

## Verification

Use virtual time in `Wave2B3MobileWakeRoamingTest` to check the offline flag, dial count and callback
sequence. Run the Wave2B3, Beta13 and Beta34 tests on each Android debug flavor, check discipline and
ratchets, then pair the iOS Dev build to an isolated Replay host and attach both appearances to #8279.

- Observed on `76df46533d` with only the regression added, the DevCutover run failed at the
  captive offline assertion (one test, one failure). After the fix, `:app:testDevCutoverDebugUnitTest`
  with `--tests '*Wave2B3MobileWakeRoamingTest*' --tests '*Beta13*' --tests '*Beta34*'` reported
  81 tests, 0 failures, 0 errors and 10 skips requiring the native library. Both captive and
  concurrent loss tests ran. The aggregate `:app:testDebugUnitTest` rejects `--tests`.
- Independent review found no blockers. To address the coverage gap it identified, the
  concurrency test now waits for an executor barrier and checks the exact event order after
  a second loss supersedes an in-flight captive recovery.
- The PR records final commit checks and paired evidence.
