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

NOT RUN: implementation, final slice gate, typecheck, ratchets, i18n, discipline check, screenshots.

## Open Gaps
Implement the action, accessible dialog, translations and safe installation-specific guidance; then complete the requested gates and captures.
