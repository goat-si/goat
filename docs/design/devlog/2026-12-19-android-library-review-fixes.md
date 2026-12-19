# Android Library review fixes

Base: `72d4d66395`. Plan: source remote fleet machines through the Library destination, then add a
durable encrypted pairing-scoped artifact cache to the list and viewer. Reproduce each finding
before the corresponding implementation; verify the destination, reconnect and offline paths,
denial, cache limits and pairing isolation. Render the changed states in both themes.

- Remote regression: `:app:contactSheetPreviewDebug --tests
  si.goat.mobile.contactsheet.LibraryNavigationGateTest.sharedRemoteSelectionStaysSelectedInDestination`
  ran 1 test, 1 failed: `Remote preview` was not on screen; the screen instead showed the local host.
  After wiring the preview fleet source to the destination, the same command ran 1 test with 0 failures.
- Offline regression: `:app:testPreviewDebugUnitTest --tests
  si.goat.mobile.ui.features.library.ArtifactControllerTest.previouslyLoadedListRemainsAvailableAfterDisconnect`
  ran 1 test, 1 failed: the previously loaded list was null after disconnect.
- Offline fix: use the Android encrypted secret store with a pairing-generation seam, seven-day
  expiry, 32 details, 16 texts, 512 KiB per text and 1 MiB total. Cached detail metadata excludes
  unopened text. Access denial invalidates all handles of that pairing; the viewer follows host
  connection state and rejects mutations offline.
- Focused Debug check: 11 controller tests and 2 cache tests, 0 failures or skips. The headless
  destination/evidence check ran 2 tests with 0 failures or skips, covering remote selection,
  offline list and viewer, and disabled viewer writes. Robolectric substitutes a test store because
  its JVM has no Android Keystore; production uses `AndroidEncryptedSecretStore`.
- At `77f33ac493`, the Debug and Release suites each ran 694 tests with 0 failures and one
  existing skipped opt-in Wave 12G render; Debug assembly and the discipline check passed.
  A subsequent boundary audit excluded cache index metadata from the RN text-size accounting;
  final-head checks and captures must be rerun after that correction.
- NOT RUN: Android Keystore/device integration, live host integration, independent security review
  and opt-in Wave 12G render.
