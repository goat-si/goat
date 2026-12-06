# Device web and mobile UX preview (2026-12-07)

Branch `goat2_opus_device_web_mobile_ux`, based on `origin/goat2` at `817e5d2b8b4`. Web, mobile and
`packages/v1/client-runtime` only; no `crates/` changes.

## What changed

### Physical iOS stream (GAP-1, GAP-13)

- `apps/web/src/v1/seam/goat2/device/hevcStreamClient.ts` uses one GHEV parser, the one goat2 gained in
  `6bce183ee3` (`parseGhevFrame` + `extractHevcNalus`). It matches the host's `ghev_envelope`: `GHEV` magic,
  version 1, flags `0x01` keyframe, `0x02` parameter sets, `0x04` discontinuity, `0x08` hvcC, two zero bytes and a
  big-endian microsecond timestamp. In hvcC mode the host sends a length-prefixed hvcC record once, then
  length-prefixed NAL units; its parameter sets feed the existing decoder probe, which configures hvcC or falls
  back to Annex-B. This branch first had its own parser; the merge with goat2 kept the shared one and moved this
  branch's stream errors and reconnect on top of it. After a discontinuity the decoder waits for a keyframe.
- JSON error frames (`{"ok":false,"code","message"}`) reach `DeviceStreamView` as a localized error.
  `sensor_conflict_9022` offers **Reset stream**, which posts
  `/api/device/physical-ios/:udid/stop-all-streams` and reconnects.
- Transient socket loss reconnects with bounded backoff (500 ms doubling to 8 s, 8 attempts, reset by a
  good frame); returning to the tab restarts a stream that gave up. Stop and unmount never reconnect.
- `403 control_disabled` keeps input connected and shows a read-only hint. `power`, `volumeUp` and
  `volumeDown` map to `lock`, `volume-up` and `volume-down` (`DeviceHardwareButton` gained the two
  volume members in both client-runtime copies; simulator and emulator streams ignore them).
- `DeviceDuoViewport` disposes both WebGL sinks on unmount; phone and stream viewports read the element
  rect on every pointer move.

### Live previews (GAP-6, GAP-11, BD-211-R1, BD-219)

- Cards from a completed `goat_screen_run` cell whose thread run is still active carry `keepLive` and keep
  their subscription, so Finder and Calendar cards no longer go blank between cells. `RECENT_MS` stays 60 s.
- `PreviewSessionPicture` holds the last frame through a transient gap only while the card is visible, not
  private and not disconnected. Explicit stop, private, capture refusal (`screenRecordingNotGranted`,
  `appNotApproved`), socket disconnect, a hidden document and a stopped card without `keepLive` wipe the
  pixels and unsubscribe. Device frames show "not updating" when stale and use the image's real aspect.
- `livePictureSource` treats an empty 200 screenshot as a failure and revokes each blob URL exactly once,
  after its replacement is published, when failures reach the limit, or when the source stops.
- Escape also pauses controlled physical iPhones; rejected calls and `{ok:false}` results both raise a toast.
  It stays armed while device summaries load. Android `waitAuth` refreshes the device list and never calls
  the iOS physical endpoints.
- BD-211-R1: browser previews stay visible for person-held and ownership-unknown tabs on web and mobile;
  private masking is unchanged. A closed tab leaves the stack at once.
- BD-219: `ThreadComputerUseStrip` renders only for intervention and hard states (stopped,
  permission needed, waiting for you, screen locked, user in control, private pause), so it no longer
  flashes on every click.

### Device settings and panels (GAP-5, GAP-9 to GAP-12)

- Settings: per-device Control on/off for connected physical iPhones; Manage opens on the clicked device;
  the Physical Apple row shows real readiness.
- Manage modal: Wi-Fi-only paired iPhones are listed (USB-only pairing checks unchanged); control can be
  turned on and off; turning Wi-Fi off asks first; USB refreshes every 10 s while the Apple tab is open and
  stops on close; the Android pairing address fills the connection address unless the user typed one.
- Workspace: physical iOS top bar offers Enable control when control is off; physical Android gets a
  transport and disconnect bar. Rail: no Power off for physical devices, Lock/Wake for physical iOS and
  Android, volume for physical iOS. Tools panel hides simulator-only controls for physical devices.
- Tools panel and ownership text are localized in all 9 languages with descriptive keys.
- `DevicePanel`: the auth prompt's dismissal lives in `DismissibleAuthPrompt`, keyed by the request, with a
  re-open chip; no state is set during render. Incomplete platforms appear in the discovery warning.
  Connected physical devices are no longer hidden behind onboarding. Failed hosts show their status detail.
- `DeviceSystemCoordinator` (mounted beside the Escape coordinator) refreshes devices after Mac wake and holds
  the power-save block while a local physical device session is open.

### Mobile companion

- `threadDevicePreviews` never offers shutdown for a device without a summary.
- `PhysicalIosDevicePreview` shows an inline error when an action POST fails or rejects and keeps the
  screenshot; the next success clears it.
- The GOAT 2 browser float shows live frames for person-held and ownership-unknown tabs; the owner
  subscription now routes by thread.

## Decisions

- The GHEV flag layout follows the host producer, not the brief; one parser serves both this branch and goat2.
- Escape and the wake/power coordinator share one device-state store, so the app keeps one device-state
  request and event stream per session. Escape needs it to pause a controlled phone from any screen.
- Old tests that asserted person/ownership hiding, a visible strip during normal agent control, or a
  retained frame after Stop encoded the previous policy; they now assert the new policy.

## Verification

All test runs went through a lock that runs one test process at a time (the Mac reached load 150).
Final numbers are on `9ab575d724c`.

- `pnpm -r --no-bail typecheck`: exit 0 (web main and v1, mobile, forge-helper and the rest).
- `pnpm check:ratchets`: exit 0. `pnpm check:i18n`: 9 languages, 7033 keys, 0 missing, 0 new hard-coded.
- Web unit sweep over `src/v1/components/device`, `src/v1/seam/goat2/{device,preview-sessions,browser,cua}`,
  `src/desktop` and `src/host`: 131 files, 820 passed, 2 failed in `BrowserCardVisibility.test.tsx`, whose
  fixture used a stopped card; with an active card the browser folder passes 13 files, 84 tests.
- Mobile `src/features/devices` and `src/features/browser`: 12 files, 50 tests passed.
- `packages/v1/client-runtime` `src/goat2/browserOwners.test.ts` and `src/device`: 16 files, 74 tests passed.
- Every behavior fix has a test that failed first; the lane reports record the failing assertion.

NOT RUN: the browser-project Playwright suites (including the updated `BrowserPreviewCard.browser.test.tsx`),
full CI, real iPhone/Android/iPad checks, and Mac sleep/wake on hardware.
`src/hosted/HostedSecurity.test.ts` times out at the 5 s default under load while importing `App.tsx`;
it passes 10/10 with `--testTimeout 30000`. This diff does not touch `src/hosted`.

## Open items

- Remote mobile browser previews still need a host change: the host sends tab owners only to local UI
  clients (`crates/goat2-host-ws/src/ws/mod.rs`, owner broadcast) and preview frames ignore the machine.
- During normal agent control the strip and its host-wide stop button are hidden; Escape remains the
  global stop.
- Non-Korean translations of the new tool strings were machine-drafted and checked once for context.

## Review

One independent `gpt-6.1-terra` reviewer, two rounds (the repository limit).

- Round 1 on `869778bdcc0`: REQUEST_CHANGES. P1: pinned cards kept `keepLive` after their run ended; a host
  `stopped` event neither wiped nor unsubscribed; fallback screenshots stayed visible after stop or hide.
  P2: a retained device URL could outlive its revocation. Fixed red-first in `cdfec79d417`.
- Round 2 on `cdfec79d417`: REQUEST_CHANGES. P1: stopped cards without `keepLive` still showed their
  fallback image; the host-stop memory was lost on remount. P2: the source revoked before publishing the
  cleared frame. Fixed red-first in `9ab575d724c` (preview-sessions folder: 17 files, 107 tests).
- The round-2 fixes were checked by the orchestrator (diff read, gates above); a third independent round was
  not run because the repository allows two.
- The reviewer confirmed the GHEV layout against the host producer. GOAT 1 keeps a dimmed last frame after
  Stop; this slice wipes it on purpose, as the brief requires.

## Merge with goat2 (341b3aabaf8)

- `hevcStreamClient`: one parser kept (see above); tests from both sides kept where still true. A focused
  review of the merged parser by the same reviewer: APPROVE, no P0/P1.
- Translations: both sides' keys kept in all 9 catalogs (7041 keys, 0 missing).
- The goat2 `DeviceAuthModal` Wi-Fi-off test now goes through this branch's confirmation step.
- After the merge: `pnpm -r --no-bail typecheck` exit 0, `pnpm check:ratchets` exit 0, `pnpm check:i18n` clean;
  stream suites 3 files/37 tests; web sweep 131 files with 821 passed (the `DeviceAuthModal` failure was fixed
  afterwards, 8/8); mobile 12 files/50 tests.
- `src/host/hostSelection.test.ts` fails twice on goat2 itself (`isHostedBrowserOrigin` reads `loc.hostname` from a
  location without one, `src/hosted/hostedRuntime.ts`); this branch does not touch `src/host` or `src/hosted`.

## Playwright browser-card test reconciliation

`apps/web/src/v1/seam/goat2/preview-sessions/BrowserPreviewCard.browser.test.tsx` (browser project) failed 5 of 17 on
the branch. This branch had already rewritten the file for BD-211-R1 without running it, and some of those
expectations were wrong. All five fixes are test-side; no replay or takeover visibility regressed in the code.

- "shows the card after a host owner replay without a cursor action": the untouched base line
  `expect(masked()).toBe(true)` asserted the removed fail-closed ownership mask; now `false`. The live frame after
  the replay is still required.
- The stopped/working hosted browser card test goes back to the base rule, "never shows a screen-run image in a
  hosted browser card", in both statuses. The branch's rewrite had claimed a stopped hosted card shows a saved
  picture, which contradicts both the base rule and the stop-wipe rule.
- "shows local human input while host claims change": unmasked, a covered hosted card draws Expand/Collapse in
  its overlay above the webview (`[data-agent-card-overlay]`), as the other tests in the file already query; the
  old mask had drawn them inside the article.
- "a second window's card follows the same host takeover and replay": `mountSecondWindow` in
  `BrowserPreviewSecondWindow.test-helper.tsx` now gets the second window's host client (`HostProvider`); the old
  mask had short-circuited rendering, so the card never needed one. Its screenshot card now stays visible
  through the person takeover (the old assertion required no image, which was the removed hiding).
- "a replay remains visible while owners arrive": mounted at 1400 px like the other screenshot-tab tests, so
  both cards fit and the replayed live tab is fully in view; it now polls for the live frame.

Result: 17/17, twice in a row (`cd apps/web && pnpm run test:browser src/v1/seam/goat2/preview-sessions/BrowserPreviewCard.browser.test.tsx`).
Preview-sessions and browser unit folders: 30 files, 191 tests passed; `pnpm -r --no-bail typecheck` exit 0.
