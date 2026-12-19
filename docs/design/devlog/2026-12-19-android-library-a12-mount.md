# Android Library: A12 artifacts mount

- Merged Android trunk `3c84d376a02ce9d7d04349314e6cf2075929a2f2` as `658323f87b`. The conflict in `core/PreviewGoatCoreClient.kt` retains the Library and fleet preview delegates and the trunk rich-content, Git, notes, media and composer delegates. The trunk has no fleet selection store or switcher.
- `ui/features/library/LibraryScreen.kt` exposes Files, Memory and Artifacts in RN order, retaining Memory as the default (`apps/mobile/src/features/workspace/LibraryTabScreen.tsx:132,383-385`). `LibraryArtifacts.kt` mounts A12's browser with the selected machine, connection state and query, and the existing viewer route receives both row and actions taps (`LibraryTabScreen.tsx:510-545`). `LibraryDestination.kt` refreshes the list when the home stack regains focus (`LibraryTabScreen.tsx:136-137`). The native shell reserves its bottom bar via Scaffold padding.
- `PreviewInitialWorkspace.kt` extracts the existing fixture builder so `PreviewGoatCoreClient.kt` stays under 600 lines after the merge. The generated Library resource additions use the RN translations.
- Tests cover segment order and the in-shell artifacts and viewer path; existing in-shell evidence tests also check remote and unpaired artifacts states.
- NOT RUN: a red-first run on the pre-implementation source; the required Gradle wrapper was queued while implementation continued.
- NOT RUN: three-flavor gate, contact sheet, assemble and final visual inspection; queued through the prescribed wrapper.
- NOT RUN: emulator/device test; the lane brief forbids an emulator on this machine.
