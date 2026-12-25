# iOS Build 33 lane 4: demo mode for a phone without a computer

## Goal

A person who opens the app without a paired computer, such as an App Store reviewer (Guideline 2.1), can look around the whole
app with sample data and leave it again without a trace. The first launch also says what GOAT2 needs and where to get it
(AUDIT-PreLaunch-1 P1-4).

Status: written and compiled. The full suite, the Simulator run and the independent review are open.

## Baseline & Audit Evidence

- Baseline 009d00126f (Build 32 branch).
- Read in the code: without a computer the four tabs show empty states that lead only to pairing. The only demo was the launch argument
  `-goat-preview-demo`, which exists in Debug builds only.
- The preview client is part of Release builds, but its samples hold internal text (a signing team, keychain work, machine names). It
  answers no message in a thread, and its bot chat starts with a message that failed to send.
- The real screens save to `UserDefaults` and to five places below Application Support (`DemoModeStorageGuard.guardedPaths`).

## Decisions

- **Same shell, other client.** The demo is `GoatAppRootView` over `PreviewGoatCoreClient` with samples of its own
  (`DemoModeFixtures`). The preview for tests and design renders is unchanged, because `demoMode` is nil there.
- **Honest.** A bar on top always says that this is a demo. Each message gets one finished reply that calls itself a sample.
- **The way out has a step of its own.** Screens save drafts while they close. So the demo's shell goes first, then the shared stores
  forget the sample computers, then the storage is put back, and only then the real shell is built.
- **The app can be ended during the demo.** The copy of the storage stays on disk until it was put back, and the next launch does that before
  the first screen. Without a copy the demo does not start.
- **The conversation database is left out.** The real client keeps it open and the demo client does not write to it.
- **No pairing with sample data.** The preview client would accept any link. Every way to the pairing form, and every link from outside, ends the
  demo and opens the real page.
- **Texts in a table of the lane** (`DemoModeText`, nine languages), because another lane owns `Localizable.xcstrings` in this build.
- **"Computer" for "hub"** in the empty states of Threads, New task and Notes. Three older tests asserted the old words and were changed on the
  coordinator's request.
- Live view of a browser or device has no sample in Release, so its buttons stay hidden. `LiveSurfaceDestinations` is unchanged.
- The Google apps stay closed: `googleDisconnectPurgeConfirmationUIImplemented` is false.

## For the integrator

- Keys for the catalog, if the table moves there: the cases of `DemoModeText`.
- Without these uses now: `adaptive_connect_hub_title`, `adaptive_connect_hub_detail`, `source:Connect your hub`,
  `source:Connect your hub before creating a task.`

## Verification Proofs

- `swift build --build-tests` on macOS: exit 0, no warnings, on 33abc68413.
- Focused tests (demo mode, the Release guard of the preview launch, empty states, pairing): 57 XCTest and 8 Swift Testing, 0 failures. They ran
  before the last edit, which opens the pairing page after the demo.
- Native ratchets pass, discipline has 0 findings.

NOT RUN: the full `swift test`, the app on a simulator, a Release build, VoiceOver, a physical phone, the independent review. The first
two wait for disk space on the build machine.
