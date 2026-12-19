# 2026-12-19 — Wave 12G Android mount follow-up (parity passes 3 to 6)

## Goal

Mount the Wave 12G Android features from #6537 into the running app and close the 12G rows of parity pass 3
(N4-01 to N4-11, U7-25 to U7-29), pass 4 (N5-202, N5-301, N5-302, N5-304) and pass 6 (N7-505, N7-506).
Branch `goat2_nt_android_12g_mount`, based on `goat2_native_android_trunk`, with lane A9 (#6562) and lane A5 (#6570)
merged so their call sites exist.

## Approach

- One core-call interface per feature (`core/Wave12G{Agent,Review,Cloud,AddProject}CoreCalls.kt`) with defaults that
  fail as not attached, Preview implementations, and `Core*Repository` adapters. The live client (M3-INT) overrides
  the defaults. A route opens only when its screen is registered, and entry points are gated on `canOpen`.
- Registrations live in `features/*/…Destinations.kt` and are called with one line each from
  `ui/workspace/WorkspaceDestinations.kt`. The keeper's `WorkspaceDestinationsUniqueRegistrationTest` now lists the
  four 12G lanes and the new task lane, and every route is registered by exactly one lane.
- The QR approval launcher is provided above the navigation host (`ui/workspace/WorkspaceShell.kt`), so the pairing
  screen's scanner and paste field open the 12G approval sheet.
- The approval signer is a port of RN's Android Keystore signer (AES-GCM wrapped Ed25519 seed, same alias and
  preferences, API 28+ platform `BiometricPrompt`, invalidation mapped to `ERR_BIOMETRIC_INVALIDATED`, fail closed
  when no key is bound).

## Row status

| Row | Status | Note |
|---|---|---|
| N4-01 | Partial by design | Routes registered with Preview data; live calls fail closed until M3-INT binds them |
| N4-02 / N5-202 | Closed | Keystore signer, approval entry, launcher provided at the shell |
| N4-03 | Partial | New-task links run through A9; existing-thread `?prompt=` needs A1 (intent + `Thread` param) and A3 (mount `ThreadPromptLinkHost`) |
| N4-04, N4-06, N4-07, U7-28 | Ready to mount | A3 mounts `SubagentFloatingCapsule` and `ComposerTriggerMenu` in the thread |
| N4-05 | Ready to mount | A6 mounts `PRInlineReviewScreen` for `ThreadReview` / `ThreadReviewComment` |
| N4-08 | Partial | Overview sections and partial-removal refresh done; draft cleanup needs A9's project-indexed `RemovedProjectDraftCleaner` |
| N4-09, N4-10, N4-11 | Closed | |
| U7-25 | Closed | Five Add Project routes registered |
| U7-26 | Ready to mount | `GoatAccountCard` (Connections) and `ThreadCloudRunStatusCard` (thread) |
| U7-27 | Closed | `ThreadAgents` and `ThreadBackgroundWork` registered |
| U7-29 | Partial | Share parsing and handoff done; A1 adds the `ACTION_SEND` filter and mounts `IncomingShareHandoff` |
| N5-301 | Closed here | A2 mounts `DecisionHistoryClockButton` in the Inbox header |
| N5-302, N5-304 | Closed | |
| N7-505 | 12G half closed | `AddProject` carries `environmentId` and seeds the source screen; A9 (#6562) passes the machine from New task with its own port of RN `sendsSelectedEnvironment` |
| N7-506 | Ready to mount | `DecisionInboxEntry` for A2 (home list) and A10 (adaptive sidebar) |
| N8-502 | Closed | A7's `registerPullRequestDestinations` owns `PullRequests`; this lane is in both lists of the registration test |
| N8-503 | After #6562 | Merge the trunk once #6562 lands and use A9's `rememberNewTaskFlow(coreClient).store` |
| N8-504 | Guarded | `Wave12GShellQrLauncherTest` renders the real shell and fails without the provider (proven red) |
| N8-509 | Closed | `new/add-project?environmentId=` links keep the machine |

## Process

P: plan audited twice by `gpt-6.1-terra` xhigh. B: workers on `gemini-4-neon` high, one row or package each, every
row red first. C: independent review by `gpt-6.1-terra` xhigh (a model that wrote none of the code) over three rounds:
round 1 found the unmounted QR launcher, static Decisions snapshot, no-op draft cleaner and attachment releaser, and
hidden overview load errors. Round 2 found image staging falling back to a temporary URI. Round 3 found New task not
passing the machine to Add project; a lane-side port was reviewed and found to miss RN's chosen and reachable rules,
and it was withdrawn because A9's #6562 carries the complete port and lands first. The other findings were fixed red
first.

## Proofs

- `:app:testDebugUnitTest :app:assemblePreviewDebug` on the final head (see the pull request for the head SHA and counts).
- `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings. `git diff --check`: clean.
- Headless Robolectric renders, Light and Dark, for every changed screen and state (33 states).
- NOT RUN: emulator or device runs (no emulator on this machine), real biometric prompt and Keystore signing, live host
  transport.

## Open

- P2 fix forward: review images under 10 MB in a supported format are copied unchanged. RN also fits them to its
  maximum dimension (`composerImages.ts:1155-1163`).
- The hooks in the table above belong to lanes A1, A2, A3, A6, A9 and A10.
