# Native iOS Terminal s6b

Base: `e07f88e40bcc67293c83de899379a1648d7afce3`.

Plan: match RN Terminal navigation, input, controls and access, using protocol methods with throwing defaults and preview implementations. Test input, target selection, permissions, persistence and close behavior, then verify the pushed SwiftUI screen with headless simulator renders.

Implemented a first pass of terminal identifier allocation, key ordering and modifier encoding, bracketed compose and clipboard paste, font-size persistence, close copy, route registration, client operation hooks and SwiftUI chrome. The view reads only snapshot output lines; it is not a VT terminal or a live output subscription. The preview project-script operation explicitly fails because no project script fixture is available. Reconnecting input is rejected visibly rather than queued. This is not ready to merge as RN parity.

RN references: `apps/mobile/src/features/terminal/TerminalHeader.tsx:63-149`, `TerminalOverlayControls.tsx:36-69,72-183`, `ThreadTerminalRouteScreen.tsx:117-140,202-205,545-569,600`, `terminalRouteHelpers.ts:32-45`, `terminalInput.ts:18-96`, `terminalClose.ts:9-23,38-57`, `TerminalComposeSheet.tsx:18-44,73-94`, `apps/mobile/src/features/threads/ThreadRouteScreen.tsx:883-950`.

Checks run during development: `swift test` executed 631 tests, 8 skipped, 0 failures; `swift build --build-tests -Xswiftc -warnings-as-errors` succeeded. Generic iOS Simulator `xcodebuild` with warnings as errors succeeded; an opt-in simulator snapshot test passed and wrote four headless previews. The screenshots show a remaining overlap between the fit pill and first output line on iPhone. `CALayer.render` does not prove live glass compositing or input behavior.

NOT RUN: live host and output streaming, real terminal emulation, Korean IME, paired-host device E2E, or a complete RN parity audit. This branch must not be treated as ready for merge.

## Ghostty implementation follow-up

Base: `ff18f62bbfbeddf6db15128d2fcac34194a255d2`. Implementation: `82e76b0fa1a5a8ca40d64f98e5fc760c468dd3b8`. RN reference: `67b5a7b11abce9d97bafa8faabb81fba56fa59bc`, especially `apps/mobile/src/features/terminal/NativeTerminalSurface.tsx:274-319` (output writer and input/resize callbacks), `apps/mobile/src/features/terminal/ThreadTerminalRouteScreen.tsx:463,951-962` (reconnect and surface), and `apps/mobile/modules/goat-terminal/ios/GoatTerminalCoreView.swift` plus its adjacent helpers. The native core follows that implementation and is split to respect the Swift line limit. Ghostty C callbacks are created outside the main actor because its I/O callbacks run on worker threads; the earlier actor-inherited callbacks trapped in the simulator test runner.

The iOS package links the existing GhosttyKit framework by relative path, only on iOS, along with its framework and C++/z dependencies. The new output protocol method defaults to the not-attached error, is cutover gated, and has a bounded replaying preview. The screen subscribes while mounted; output history is bounded, and reconnecting input queues and flushes in order. A preview `build` project script opens a fixture. Ghostty notices are bundled as `apps/mobile-ios/Sources/Resources/TerminalThirdPartyNotices.md`; no existing native license page data source was found. Obsolete snapshot renderer controls and command/kill paths were removed; tests of removed text-parser controls were replaced with tests of the VT stream and renderer.

Checks on the implementation tree: `swift build --build-tests -Xswiftc -warnings-as-errors` passed; `swift test` ran 638 tests, 9 opt-in snapshots skipped, 0 failures. The generic iOS Simulator `xcodebuild` with warnings as errors passed. The opt-in terminal simulator snapshot test ran one test with 0 failures and wrote four images; all four showed colored output and a cursor, and the fit control did not cover the first line. The test runner logged `error: NoHomeDir` from Ghostty during startup despite passing. The reconnect test was first run red and then passed, and stream cancellation, replay buffer bounds, modifier mapping and resize convergence were covered by the focused suite.

NOT RUN: live FFI host and paired-host E2E (the live client binding is a separate lane); interactive touch selection, clipboard and Korean IME verification; installed app or Release/device build; linked binary size delta (each vendored static archive is 24 MiB on disk). Screenshots are headless simulator renders and do not establish those interactive behaviors. Independent review is still required before merge.

A follow-up review found that the screen did not expose reconnect, and a failed queued write allowed later input to overtake it. Commit `44af299d530045adc135bbf02da2e764f82c7ebc` adds automatic reconnect on the reconnecting state, a visible retry action, FIFO retention after a failed flush, and queue removal on close. The retry-order regression failed before the fix and passed afterward. On that code, `swift build --build-tests -Xswiftc -warnings-as-errors` passed and `swift test` ran 640 tests, 9 skipped, 0 failures.

NOT RUN on the follow-up commit: generic iOS Simulator build and refreshed four snapshots. The shared simulator lock was held by another task after the earlier successful capture; this lane had already removed its DerivedData at the requested cleanup step, and the brief prohibits a clean rebuild. The preceding iOS build and four screenshots apply to `82e76b0fa1a5a8ca40d64f98e5fc760c468dd3b8`, before this reconnect-only follow-up. Final-head iOS verification remains for the coordinator.

## State at the first pull request (2026-12-19)

- Queued terminal actions are tied to the terminal that was active when they were asked for and are dropped if
  another terminal is active when they run (RN target token, `ThreadTerminalRouteScreen.tsx:489-509`).
- The action queue holds at most 256 waiting actions. Past that, input is refused with "Terminal input queue is
  full." RN's chain has no bound; this is a native safeguard against a stalled host. The test blocks the first
  write, fills the queue, checks the refusal and banner, then drains and checks the queue accepts input again; it
  failed before the bound was added.
- Light appearance: the header title, folder path and key bar used the palette's `terminalForeground`, which is
  `#ECECEC` in both appearances in the default palette, so they were near-white on the light terminal. They now
  take the terminal theme's ink, as RN does (`TerminalOverlayControls.tsx:221-240`), and the header buttons take
  the primary text tint like the thread header. Before and after simulator renders were inspected.
- Headless capture limit: `CALayer.render` draws a toolbar item whose label is `Label` as nothing (a minimal
  NavigationStack probe drew an `Image` item black and a `Label` item not at all). Thread header glyphs therefore
  look white in Light headless renders; a composited simulator capture is needed to judge them.

NOT RUN: live terminal output and input against a host, Korean IME, interactive selection and clipboard, linked
size delta, composited simulator captures of the app (the app target is generated by XcodeGen, not installed here).


## Terminal parity follow-up (2026-12-19; incomplete)

Base `f75a4b2db0c1717dafadf2676af8c807c3b60195`. Local work changes the reconnecting chrome, keyboard controls, split-view back action and fit overlay. RN references: `apps/mobile/src/features/terminal/TerminalOverlayControls.tsx:82-135,210-260,276-372`, `TerminalHeader.tsx:54-61`. These UI changes have not been built or visually verified and must be reviewed before integration.

The output subscription exposes `AsyncThrowingStream<Data, any Error>` (`apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol.swift:103`), and its preview implementation finishes normally after replay (`apps/mobile-ios/Sources/Protocols/PreviewGoatCoreClient+TerminalAndPrs.swift:6-14`); a finished stream alone does not prove shell exit. The route does not provide a terminal-output handoff to the thread composer, so attachment controls remain hidden.

`swiftc -frontend -parse` accepted the changed Swift files; `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` reported 0 findings before this devlog update. NOT RUN: red-first terminal navigation tests, Swift builds, focused and full tests, simulator renders and visual inspection. The observed one-minute system load exceeded the brief's limit of 24, so no build was started. The exit-navigation row remains unfinished.
