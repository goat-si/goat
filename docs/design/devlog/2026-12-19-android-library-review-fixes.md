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
- NOT RUN: complete preview suites, assembly, discipline check and final captures.
