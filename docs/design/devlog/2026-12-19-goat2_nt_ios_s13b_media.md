# Native iOS S13b: Media Studio RN Parity & Route Registration

Lane NT-iOS S13b rebuilds the native iOS Media Studio surface (`apps/mobile-ios/Sources/Features/MediaStudio/`)
1:1 to shipping React Native (`apps/mobile/src/features/media-gen/*`, `Stack.tsx:675-681`,
`packages/goat2-client/src/media*.ts`) and registers the `MediaStudio` route. Branch
`goat2_nt_ios_s13b_media`, base `goat2_native_ios_trunk`.

## Closed rows

- Pass-1 `TICKET-23`: replaced fabricated Media Studio UI ("Media Studio" title, "All Types"/"All Sources"
  menus, search bar, "Clear", Audio kind & audio empty copy, cache fraction header, `MediaGenerateSheet`,
  `MediaAssetPreviewSheet`, "Active jobs" percentage bars, "Gallery" header) with RN `"Media"` /
  `"Choose image"`, filter pills (`All`, `Images`, `Videos`, `Saved`), conditional `"Providers"` toolbar
  action, 2-column balanced masonry gallery, pending/failed generation tiles, bottom prompt capsule
  (`Image`, `Video`, `Edit` modes, `+` `Library`/`Photos` reference picker, horizontal option pills),
  options/providers sheets, and full-screen viewer.
- Pass-2 `U5-38`: filter chips (`All`/`Images`/`Videos`/`Saved`) and inline bottom prompt capsule with
  `Image`/`Video`/`Edit` modes; no separate generate sheet.
- Pass-2 `U5-39`: tapping a library item opens the full-screen dark `MediaStudioViewer` (with `Close`/`Info`,
  conditional `Before`/`After`, horizontal paging, pinch-zoom/pan/pull-to-dismiss reusing `ImageLightboxPhysics`,
  and bottom actions `Share`, `Favorite`, image-only `Edit`, `Reuse`, `Copy`/`Copied`, `Delete` with
  confirmation), not a Done sheet.
- Pass-5 route table `MediaStudio`: registered `.mediaStudio(environmentId:)` in `GoatAppDestinations.swift`
  (title `"Media"`, card push, linking `"media/:environmentId"`).

## Decisions & Wiring

- **Fail-closed host seam (M3-INT)**: all 11 Media Studio methods on `GoatCoreClientProtocol` default to
  throwing `GoatCoreError.coreBindingNotAttached`; `CutoverGatedGoatCoreClient` gates them and
  `PreviewGoatCoreClient` backs preview/demo mode with `PreviewMediaStudioClient`. When unattached,
  `MediaStudioScreen` renders RN's `"Connect a host"` state without faking data.
- **Unregistered destinations stay hidden**: `"Connect key"` opens `MediaStudioProvidersSheet` when
  providers exist and falls back to `SettingsProviderAccounts` only when
  `navigator.canOpen(.settingsProviderAccounts)` is true; it never opens a substitute screen.
- **Per-environment session persistence**: `MediaStudioSessionCache` owns one `MediaStudioViewModel` per
  `environmentId` (mirroring RN `useMobileMediaStudio.ts:29-59` and `events.ts:4-17`) so navigating away
  and back preserves prompt drafts, references, and pending/failed jobs while re-attaching the latest client.
- **Transport-backed URL resolution & sharing**: host-relative `/api/media-gen/file/...` paths resolve
  through `resolveMediaFileURL(environmentId:path:)`; `MediaStudioViewer` keys resolution on active/source
  URL values plus `mediaURLGeneration` so library refreshes rotate expiring signed tokens cleanly. Sharing
  always downloads via `downloadMediaFile(environmentId:path:fileName:mimeType:)` across every accepted
  scheme (`http`, `https`, `file`, `/api/...`) and shares the local file preserving filename/MIME.
- **Entry-point hooks (not edited by this lane)**:
  - Shell account menu (`Features/Workspace/WorkspaceAccountMenu.swift`): already wired and gated on
    `navigator.canOpen(.mediaStudio)` with single/multi-machine selection; registering `.mediaStudio`
    activates it automatically.
  - Composer `+` menu (composer lane, PR #6507): gate the `"Media Studio"` action on
    `navigator.canOpen(.mediaStudio)` and call `navigator.navigate(.mediaStudio(environmentId: machineId))`.
  - Lane S10 (`Features/GitWrite/M4BRouteRegistry.swift`, `M4BScreenFactory.swift`): untouched;
    `MediaStudioClientProtocol`, `PreviewMediaStudioClient(isOffline:)`, and `MediaStudioScreen(client:onBack:)`
    remain source-compatible.

## Missing host calls (M3-INT bridge)

All 11 `GoatCoreClientProtocol` Media Studio methods throw `GoatCoreError.coreBindingNotAttached` until live
host endpoints are wired (RN call sites on `origin/goat2`):

- `fetchMediaCapabilities(environmentId:)` -> `apps/mobile/src/features/media-gen/api.ts:131-144`
- `fetchMediaLibrary(environmentId:query:)` -> `apps/mobile/src/features/media-gen/api.ts:79-94`
- `updateMediaLibraryItem(environmentId:itemId:saved:)` -> `apps/mobile/src/features/media-gen/api.ts:96-104`
- `deleteMediaLibraryItem(environmentId:itemId:)` -> `apps/mobile/src/features/media-gen/api.ts:106-113`
- `generateMedia(environmentId:request:)` -> `apps/mobile/src/features/media-gen/api.ts:196-245`
- `uploadMediaInput(environmentId:data:mimeType:)` -> `apps/mobile/src/features/media-gen/api.ts:115-129`
- `setMediaProviderEnabled(environmentId:provider:enabled:)` -> `apps/mobile/src/features/media-gen/api.ts:146-161`
- `saveMediaProviderKey(environmentId:provider:apiKey:)` -> `apps/mobile/src/features/media-gen/api.ts:163-178`
- `deleteMediaProviderKey(environmentId:provider:)` -> `apps/mobile/src/features/media-gen/api.ts:180-194`
- `resolveMediaFileURL(environmentId:path:)` -> `apps/mobile/src/features/media-gen/MobileMediaTile.tsx:30-31`, `MobileMediaViewer.tsx:79-83`, `apps/mobile/src/lib/environmentMediaUri.ts`
- `downloadMediaFile(environmentId:path:fileName:mimeType:)` -> `apps/mobile/src/features/media-gen/mobileMediaShare.ts:10-15`

## Review & Verification (exact final head recorded in PR)

- **Independent C-Gate review** (`codex / gpt-6.1-terra xhigh`, 2 rounds):
  - Round 1 FAIL on `9ffcb8b6baacae4636d83a183781fc8eaa094883`: fixed host-relative URL resolution,
    per-environment session cache, and filter/epoch-guarded rollback (`ba68b9b837aeaa55682dd0ad1f90e5289573d52f`);
    live-client default and unregistered `SettingsProviderAccounts` findings withdrawn under lane charter.
  - Round 2 FAIL on `ba68b9b837aeaa55682dd0ad1f90e5289573d52f`: fixed transport-backed file download/share
    (`downloadMediaFile` + `prepareShareFile` + `MediaStudioShareSheet`) and viewer URL resolution re-keying
    (`MediaViewerResolutionKey` + `mediaURLGeneration` refresh invalidation) with regression tests in
    `MediaStudioURLAndShareTests.swift`. No third round (2-round limit).
- `swift build --package-path apps/mobile-ios --build-tests -Xswiftc -warnings-as-errors`: PASS (exit 0, 0 warnings).
- `swift test --package-path apps/mobile-ios -j 4 --skip-build`: PASS (1,309 XCTests with 29 opt-in skipped + 178 Swift Testing tests in 25 suites = 1,487 tests, 0 failures).
- `xcodebuild build -quiet -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES CODE_SIGNING_ALLOWED=NO`: PASS (exit 0, 0 warnings).
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Headless Light & Dark PNG snapshots rendered from final head and uploaded to PR via `scripts/pr-evidence-upload.sh`.

NOT RUN: paired live GOAT Dev host E2E walkthrough (live host media endpoints belong to M3-INT), live iOS Simulator `PhotosPicker` / `UIActivityViewController` / Korean IME keyboard interaction on a booted simulator, load and flake proofs.

## Pass-7 Follow-Up (`goat2_nt_ios_s13b_media_pass7`, base `goat2_native_ios_trunk`)

- **Closed rows owned by S13b (`#6597`)**:
  - `P7T2a-12`: switched `MediaStudioPromptCapsule` from single-select `PhotosPickerItem?` to multi-select
    `[PhotosPickerItem]` with `maxSelectionCount` matching RN `PROVIDER_SEND_TURN_MAX_ATTACHMENTS = 100`
    (`composerImages.ts:987,1038`, `MobileMediaPromptCapsule.tsx:76-87`), routed through tracked/cancellable
    slot-reserving `MediaStudioViewModel.enqueueReferenceUploads`, and replaced the separate stacked
    `referencesRow` with `MediaStudioPromptInlineWrapLayout` matching RN `flex-row flex-wrap items-center gap-1`
    + `min-w-[120px] flex-1` (`MobileMediaPromptCapsule.tsx:160-200`). Verifies Claim 2 (`U5-38`).
  - `P7T2a-13`: added `MediaStudioViewModel.deleteFromViewer(_:)` and updated `MediaStudioViewer.confirmDelete(_:)`
    so confirming Delete dismisses the viewer immediately (`viewerItemId = nil` / `onClose()`) even when >1 items
    exist, matching RN `MobileMediaStudioScreen.tsx:357-360`.
- **Rebutted / out-of-scope rows & Claim 4**:
  - `P7T2a-10` (Composer `+` menu `"Media Studio"` row, `Features/Thread/ThreadComposerComponents.swift:524-539`
    vs RN `ComposerAttachmentButton.tsx:34-56`): owned by Composer lane (PR `#6507`); hook stands
    (`navigator.canOpen(.mediaStudio)` -> `navigator.navigate(.mediaStudio(environmentId: machineId))`).
  - `P7T2a-11` (11 Media Studio host RPCs defaulting to `coreBindingNotAttached` in
    `Protocols/GoatCoreClientProtocol.swift:288-336`): owned by M3-INT (`#6485`); screen fails closed to RN
    `"Connect a host"` (`MediaStudioViewModel.swift:201-205,324-327`).
- **Independent C-Gate review** (`antigravity / gemini-4-neon xhigh`, fresh reviewer):
  - Round 1 FAIL on `1431af7e406dffe308d085ca005263bd3685e858` (3 P1, 5 P2): fixed `MediaStudioPromptInlineWrap.layout`
    `isFinite` / `<= 0` / `.infinity` / `.nan` handling, tracked & cancelled batch photo uploads in `dispose()`,
    and added in-flight `reservedReferenceSlots` + unified `enqueueReferenceUploads` (also eliminating duplicate loop
    and premature `.prefix(slots)` drop) with regression tests in `MediaStudioPass7ParityTests.swift`.
  - Round 2 FAIL on `ceabfabaf5a5d49978c0ab49cb17579161c82015` (all 3 R1 P1s closed; 1 new Swift 6 iOS P1):
    marked `MediaStudioPromptCapsule.normalizeImageData` `nonisolated` and verified clean generic iOS Simulator
    `xcodebuild` with `SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`. No third round (2-round limit). Final verification
    counts recorded in PR body.
