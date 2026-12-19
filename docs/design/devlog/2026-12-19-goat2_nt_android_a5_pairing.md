# 2026-12-19 — Android lane A5: pairing and connections

## Goal

Port the React Native pairing and connection pages to the native Android app (`apps/mobile-android`) with no UX
difference from RN's Android variant (`origin/goat2` `apps/mobile/src/**`): routes `Pair`, `ConnectionsNew`,
`SettingsEnvironmentNew` (all RN `ConnectionsNewRouteScreen`) and `Connections` (RN `ConnectionsRouteScreen`),
scan-first pairing with the camera, paste, Advanced, the Pen verification card, Pen pairing links, the approval
QR hand-off, and removal of the invented pairing cards.

## Baseline

- Branch `goat2_nt_android_a5_pairing`, base `origin/goat2_native_android_trunk` `7122ab1cf465` (observed after
  `git fetch`), with lane A1's navigator (`origin/goat2_nt_android_a1_shell_nav` `98ae355bd1`) merged first
  because the trunk does not contain it yet.
- Audit rows: pass 2 U4-10, U4-11, U4-12, U4-13, U4-14, U4-15; destinations of U1-12 and U1-18; pass 1 TICKET-13.

## Plan and result

| Row | RN truth | Native result |
|---|---|---|
| U4-10 | Pushed page, intent copy, scan first (`connectionsNewRouteHelpers.ts:57`) | `PairingRouteScreen` registered for Pair, ConnectionsNew, SettingsEnvironmentNew; title and hint per intent (`PairingCopy.kt`) |
| U4-11 | Camera on tap, permission flow, flashlight, cancel (`PairingScanCard.tsx`) | `PairingScanCard` mounts `LiveQRScannerView` (Camera2, torch); pure Kotlin QR decoder `core/qr`; RN permission flow and Settings dialog |
| U4-12 | Paste pairing link, collapsed Advanced with Pen link and address + code | `PairingManualSection`, paste through the clipboard, header check submits the last edited field |
| U4-13 | Pen verification states, retry, cancel, completion | `PairingViewCard` + `PairingPenFlow` (held invite, attempt invalidation, cancel/discard queue, identity, hub choice) |
| U4-14 | Approval sheet for mesh-join and temporary web QR | Classified and handed to `LocalQrApprovalLauncher` (12G's sheet is not on the base) |
| U4-15 | No host switcher, reconnect, build identity, cutover cards | Old `PairingScreen`, `PairingComponents`, `PairingViewModel`, `PairingUiState` deleted ("Runtime" row gone) |
| U1-12 | Paired hosts → SettingsEnvironments | Machines page belongs to 12F; not registered by this lane |
| U1-18 | Pair a machine → SettingsEnvironmentNew | Registered; `GoatNavigator.openAddEnvironment()` for the row |

## Decisions

- Host calls live in `core/pairing/PairingHost.kt`, reached as `GoatCoreClient.pairingHost`; every call defaults to
  "not attached". `PreviewPairingHost` holds the demo data for the Preview build.
- QR decoding: the app may not add a dependency, so `core/qr` is a plain Kotlin QR decoder (versions 1-40,
  Reed-Solomon, numeric/alphanumeric/byte/ECI), tested on generated PGM fixtures.
- `openAddEnvironment` opens the page over the Settings list when a lane has registered `Settings`; until then it
  opens the page alone, so Back returns to the caller (the navigator throws for unregistered routes in debug).
- Approval QR without a launcher shows RN's "invalid approval QR" copy; nothing is approved without the sheet.
- Code review round 1 (Codex `gpt-6.1-terra` xhigh) found three P1s, fixed with red-first tests: the Pen
  cancel/discard queue (RN `pendingCancelRef`), a hub save that fails no longer replaces the old hub, and the header
  Back asks before cancelling a running pairing. The fourth P1 (no approval launcher) is the hand-off above.
- Code review round 2 found one P1: the cancel/discard queue ran in the page's scope, so leaving right after
  Cancel could drop it. It now runs on the cleanup scope that outlives the page
  (`leavingWhileACancelIsPendingStillFinishesTheCancelAndDiscard` fails without the fix). No third round.

## Proof

Observed on the final head (fresh run, `--max-workers=1`):
- `:app:testDebugUnitTest`: preview 364, dev 364, production 364 tests, 0 failures; `contactSheetPreviewDebug` 3, 0 failures.
- `:app:assemblePreviewDebug` passed; `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` 0 findings.
- 24 headless renders (12 states, Light and Dark) from `PairingContactSheetTest`.
- A run with three workers ran the Kotlin daemon out of its 2 GB heap compiling three flavors at once; the
  passing run used one worker and `-Pkotlin.daemon.jvmargs=-Xmx3g` on the command line.

- NOT RUN: emulator or device capture (no emulator on this host); evidence is headless Robolectric.
- NOT RUN: live pairing against a GOAT host (the live client, lane M3-INT, does not exist yet).

## Part 2: pass-4 rows (2026-12-19)

Branch `goat2_nt_android_a5_pairing_p4`, cut from `origin/goat2_native_android_trunk` `24a069cba7` (after #6570 merged).
One commit per row, each with a test that failed before its fix (observed).

| Row | Result |
|---|---|
| N5-101 P0 | Without a pairing host the page shows "Pairing is not attached to this build." once, disables every control including "Continue with Google", and does not query the machines list (`PairingConnectionsSnapshot.attached`, `PairingRouteUiState.hostAttached` / `accountActionsDisabled`). |
| N5-105 P0 (pairing side) | `GoatNavigator.openAddEnvironment(intent)` sends RN's route param `intent` (`"hub"`, `"change-hub"`, `"add-server"`); the shell and Library callers belong to A1 and A2. |
| N5-107 P1 | Header: "Navigate up", 56dp, bottom border on form sheets only (RN `SettingsScreen`). Sheet scrim or drag during a Pen pairing asks first through `GoatBeforeRemove` (hook in A1's navigation package). Status-bar inset left to A1. Back kept on form sheets because RN keeps it. |
| Helper scheme (E2E report) | Not changed: the trunk text is RN's literal `goat2://pair?pen=…` in every variant, and no pairing UI shows `goat2-native`. Asked the coordinator for the screen. |

- Review (Codex `gpt-6.1-terra` xhigh, two rounds). Round 1 P1: the sheet's hidden-settle watch shared a coroutine with
  cancellable animations, so a drag during the opening or the veto spring-back ended it. Round 2 P1: watching
  settled-anchor changes missed a drag released straight back at hidden. Both fixed in `watchSheetDismissal`
  (`GoatDetentSheet.kt`): animations run in child coroutines, and the watch reacts to "rests at hidden" (hidden
  offset, no animation, no finger). `GoatSheetDismissalTest` failed on each old structure (observed). No third round.
- Observed on the final head: `:app:testDebugUnitTest` preview, dev, production 662 tests each, `contactSheetPreviewDebug`
  6 classes, 0 failures; `:app:assemblePreviewDebug` passed.
- NOT RUN: emulator or device capture (no emulator on this host).
