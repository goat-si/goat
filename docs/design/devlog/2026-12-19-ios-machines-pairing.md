# Native iOS Machines sheet and pairing (lane S1b)

## Goal
The native iOS app (`apps/mobile-ios`) shows the React Native Machines sheet and the RN Add Environment pairing flow with no UX difference: every machine pill opens "Machines" (search, health chips, pin, All machines, offline-hub confirm, Pair machine), and Pair machine opens Add Environment with the camera scan first, Paste pairing link, the collapsed Advanced section, the 6-digit verification card and the hand-off to lane 12C's QR approval sheet. Closes TICKET-06, U1-23..U1-30 (sheet side) and U4-05..U4-10 (pairing side).

## Baseline & Audit Evidence
- Baseline: `goat2_native_ios_trunk` @ 515bb36fae. RN truth: `origin/goat2` @ 5ccb74afb3, `apps/mobile/src/**`.
- Observed (code read): the trunk had a "Hosts" sheet with address, route badge, Reconnect and a long-press Remove host (`Features/Pairing/PairingComponents.swift`), a "Pair a GOAT 2 host" sheet with QR / Link / Code paste tabs (`PairingSheetView.swift`), and a 1509-line `LiveQRScannerView.swift` with no call site.
- RN sources ported: `features/fleet/FleetSwitcherSheet.tsx`, `features/fleet/fleetModel.ts`, `state/steadyShells.ts`, `features/connection/{ConnectionsNewRouteScreen,PairingScanCard,PairingManualSection,PairingViewCard,IncomingPenLinkCard,PairingDiagnostics}.tsx`, `pairingClipboard.ts`, `pairing.ts`, `pairingErrorCopy.ts`, `pairingDiagnosticsCopy.ts`, `connectHubIntent.ts`, `penHubPairing.ts`, `confirmHubRemoval.ts`, `state/use-remote-environment-registry.ts:205-239`, `packages/goat2-client/runtime/connection/pairingDiagnostics.ts`, `packages/shared/src/qrApproval.ts:42-43,363-377` (approval QR shape only).

## Decisions
- No core binding is linked into the iOS package, so Pen pairing (dialling, code, checking, paired) and the saved hub sit behind feature service protocols (`PenPairingService`, `PairingHubStore`) whose shipping implementations fail closed (`coreBindingNotAttached`). A demo service exists only under `#if DEBUG` for renders.
- Lane 12C owns the approval QR classifier and sheet (coordinator ruling). Add Environment takes an injected classifier result (`approval`, `notApprovalQR`, `expired(mesh|web)`, `invalid`) and calls `onApprovalQR(raw)`. Until it is wired, approval-shaped strings are recognised by shape only (RN `isBlockedExternalApprovalDeepLink`) and never reach Pen or hub extraction.
- The visible Add Environment title follows RN `pairingScreenCopy` (Pair a machine, Change machine, Pair another machine, Add route), which RN sets over the stack title "Add Environment" at mount.
- iPhone pushes Add Environment on the shell stack after the Machines sheet closes; the iPad split shell has no stack yet, so it keeps a sheet until the shared navigator lands.
- Out of scope, reported: `MobileAccountSignInCard` (no native cloud session client), pull-request routing per machine (U4-11, rendered by the Settings Environments page), machine pill entry points in each tab.
- Plan audit: two rounds (FAIL, then near-pass); code review and security review: two rounds each.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_nt_ios_s1b_machines_pairing | S1b | Machines sheet, Add Environment | merge 1954d39a81 of trunk 6843c4220f (2026-12-19) |

## Verification Proofs
- `swift test` in `apps/mobile-ios` on 5c73651aa7: 443 tests, 0 failures, 4 skipped (skips predate the branch). After merging trunk 6843c4220f: 625 tests, 0 failures, 7 skipped (all trunk skips).
- `swift build -Xswiftc -warnings-as-errors` on 5c73651aa7: Build complete, 0 warnings.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Red-first: `PairingFlowTests` and `PairingInputClassifierTests` failed to compile before the implementation; the review-round fixes' tests failed to compile against the pre-fix sources. Fleet tests: two mutations (online count, filter reset) caused 4 failures, then restored.
- Headless macOS ImageRenderer renders, Light and Dark, of the Machines sheet and Add Environment states (AppKit text fields draw as placeholders in this renderer).
- NOT RUN: iOS Simulator captures (no Xcode project in the repo; XcodeGen is not installed on this machine), live camera scan, Pen pairing against a real machine, 12C approval sheet hand-off.

## Open Gaps
1. Core calls for Pen pairing (pair, resume, cancel, identified, paired machines, pending, inspect invite, recover identities) and the saved hub (load, remember, dependents); until then pairing fails closed.
2. Wiring: register `SettingsEnvironmentNew` (card) and the Machines form sheet in the shared navigator; replace `PairingApprovalScan.notWired` with 12C's classifier and present its sheet from `onApprovalQR`.
3. Tabs read `FleetUIStore.selectedEnvironmentId` (nil = All machines) for their filters and use `MachinePillSurface.action` for their pills; Settings Environments mounts `machineRemovalConfirmation` and passes `onSetHub`.
4. Simulator Light/Dark captures after the trunk keeper merges.
