# Fleet offline machine SSH recovery

## Goal
Offer offline-machine SSH recovery guidance and copyable commands in Fleet.

## Baseline & Audit Evidence
Baseline: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.
Observed: `packages/contracts-rs/src/generated/MachineStatus.ts:8` exposes state and last-seen time but no SSH target or service data directory. `crates/goat2-host-service/src/service/systemd.rs:31` parses service status and restart and defaults the directory when omitted (`:59`). A default directory is not evidence that the offline machine uses that installation. `apps/web/src/fleet/useAddMachine.tsx:61` exposes SSH host discovery and connection, not an offline machine restart action.

## Decisions
The recovery instructions need to distinguish a managed service from an app-owned host and identify the installation before restarting it. No production behavior has been changed yet.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
| --- | --- | --- | --- |
| goat2_pr077-fleet-offline-ssh-recovery | implementation lane | offline recovery | `52a2fa1ce43` (test only) |

## Verification Proofs
On baseline plus test commit, `pnpm --filter @goat2/web exec vitest run --project unit src/fleet/FleetMachineSshRecovery.test.tsx` failed all 3 tests because the recovery menu entry does not exist. The prescribed `pnpm --filter @goat2/web test -- FleetMachineSshRecovery` selected unrelated suites and was interrupted; it printed two failures in `V1ThreadComposer.test.tsx` before interruption.

At audit time NOT RUN: implementation, final slice gate, typecheck, ratchets, i18n, discipline check, screenshots.

## Open Gaps
The initial implementation gap was addressed in the follow-up below.

## Implementation and verification
The offline row menu opens guidance, with machine name and last-seen time, a user-filled SSH command, separate app-owned and service-installed host instructions, and a copy result for each command. No connection or restart is performed by the app. Status and restart are parsed by `crates/goat2-host-service/src/service/systemd.rs:33` and `:49`; `--data-dir` and the `GOAT2_DATA_DIR` override are parsed at `:38-43`, with the home default at `:59-61`. The actual executable is `goat2-host`, so the original RED assertion spelling was corrected without changing its intended service-status check.

- RED: `pnpm --filter @goat2/web exec vitest run --project unit src/fleet/FleetMachineSshRecovery.test.tsx`: 3 failed due to absent recovery action before implementation.
- `pnpm --filter @goat2/web exec vitest run --project unit src/fleet/FleetMachineSshRecovery.test.tsx`: 3 passed.
- `pnpm --filter @goat2/web exec vitest run --project unit src/fleet/FleetMachineSshRecovery.test.tsx src/fleet/machineActions.i18n.test.tsx`: 4 passed.
- `pnpm --filter @goat2/web exec vitest run --project browser src/fleet/FleetMachinesTable.browser.test.tsx`: 4 passed.
- `pnpm --filter @goat2/web exec playwright test e2e/fleet-ssh-recovery.spec.ts`: 2 passed; Vite reported ResizeObserver loop notifications in both runs.
- `pnpm run check:i18n`: 9 languages, 0 missing, 0 problems, 0 new hard-coded strings.
- `pnpm run check:ratchets`: passed after removing a new manual memo hook.
- `pnpm -r typecheck`: passed on the final implementation.
- Light/dark fake-host captures checked visually; initial transparent dialog was corrected and recaptured.

NOT RUN: remote SSH or live service restart; this slice provides guidance only. CI and PR creation are owned by the coordinator.

## Review round 1 (2026-12-12)

Independent review (Codex gpt-6.1-terra, high) of `beaea3e4d0a`: APPROVE, no P0/P1. Fixed before the pull request:

- P2: the table passed a new close callback on every fleet update, which re-attached the dialog's focus trap and moved
  keyboard focus to the first copy button. The dialog now keeps the latest callback in a ref and attaches the trap once.
  Proof: `FleetMachineSshRecovery.test.tsx` "keeps keyboard focus where the reader put it when the fleet updates" fails
  before the fix (focus moved) and passes after.
- P3: the last-seen time showed the raw timestamp; it is now formatted in the reader's locale, as GOAT 1's machine
  settings did. Proof: the dialog test asserts the localized text and the absence of the raw timestamp.
- The e2e spec writes its screenshots to `apps/web/e2e/out/` like the other specs, instead of a folder in the
  user's home.
