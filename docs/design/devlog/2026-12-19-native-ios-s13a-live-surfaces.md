# Native iOS S13a: live surfaces (device preview and remote browser)

Lane NT-iOS S13a closes the pass-3 Slice C rows for the remote browser (P3C-01..09) and the device preview
(P3C-10..14), and deletes the invented Live View screen (pass-1 TICKET-21). Branch
`goat2_nt_ios_s13a_live_surfaces`, base `goat2_native_ios_trunk`.

## Decisions

- Production clients are not here yet (core bridge lane). `LiveSurfaceDestinations` registers each route only when
  its client exists, so the entry points stay hidden in Release. DEBUG preview-demo builds use the preview clients.
- Entry points are mounted by other lanes: the 12B floating capsule (`openDevicePreview` / `openBrowserPreview`),
  thread chrome S6 (the browser float overlay and the wide-thread inspector), and the future native work log
  (`openLiveView(sourceThreadId:tabId:surface:)`). This lane provides routes, closures and views only.
- Launch focus (selected device, tab, desktop surface) is bound to the navigator's presented layer and claimed once
  by the presented screen (`LivePreviewFocusedRoute`); builder probes and rebuilds never claim it.
- RN has no timed frame-load retry: the browser reloads on each new session generation
  (`liveViewCommands.ts:332-360`). The browser float ends old frame streams and resubscribes on a new generation.
- A browser input action is bound to the session its first event went out on: the service returns the generation
  and refuses later events of the action on a replaced connection. Within one session a click still completes on its
  tab across a tab switch or Stop.
- The `m4b/live-view` route was iOS-internal (no deep link or host key resolves it). Android keeps its own copy.

## Verification (head recorded in the pull request)

- `swift build -Xswiftc -warnings-as-errors`: exit 0, no warnings.
- `swift test -Xswiftc -warnings-as-errors`: 593 tests, 9 opt-in snapshot skips, 0 failures.
- iOS Simulator (Xcode 27.3, GOAT Dev iPhone, iOS 27.3): full GoatMobileiOSTests 592 tests, 0 failures; snapshot
  rerun after the evidence fix, 7 tests, 0 failures.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- C-Gate (Codex gpt-6.1-terra xhigh): round 1 FAIL (2 P1), round 2 FAIL (1 P1, service-boundary session binding),
  fixed red-first after round 2; no third round (two-round limit).

NOT RUN: paired GOAT Dev host walkthrough (no native host client exists), live keyboard and Korean IME check of the
browser address field and text dock, iPad wide-thread inspector on a device, load and flake proofs.
