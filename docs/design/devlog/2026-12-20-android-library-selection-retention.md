# Android Library selection and share retention

Merged `origin/goat2_native_android_trunk` at `52f957cf26597bea346e2e9304fe62de9785518a` in `00cb10f1d5`: retain trunk's live preview pull-request hosts and rich-content delegates, plus the Library/fleet hooks. The debug demo no longer remaps old environment IDs. A focused headless sheet regression covers PRs #6541 and #6550 on the demo thread's `host-mac-lan`.

RN `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:150-182` keeps the saved Library machine when the shared choice is All machines, then uses the fleet's online, activity and label order. The contact-sheet red run failed both `allMachinesUsesSavedLibraryChoice` and `allMachinesFallsBackToOnlineMachineBeforeOfflineActiveHost` before `0c08427b5c`.

RN `apps/mobile/src/lib/attachmentDownload.ts:17,84-105` keeps shares for 24 hours and prunes old cache entries on the next share. `BotLibraryRetentionTest.sharingRemovesExpiredFilesButKeepsRecentAndNewFile` failed on its old-file assertion before `cce7ebd136`; the retained test now also exercises the cutoff and provider read grant with an injected clock. An earlier red attempt failed before the assertion because of Robolectric's static FileProvider cache; the isolated run provided the behavior failure.

Verification at code head `cce7ebd136`: the locked `library-stage7` gate exited 0. Each of `:app:testDevDebugUnitTest`, `:app:testPreviewDebugUnitTest`, `:app:testProductionDebugUnitTest`, and `:app:testDevCutoverDebugUnitTest` reported 1,583 tests, 0 failures, 0 errors and 6 existing skipped headless-render tests. `:app:contactSheetPreviewDebug` reported 53 tests, 0 failures/errors/skips, including the demo thread routes and eight Library navigation tests. `:app:assemblePreviewDebug` and `:app:assembleDevCutoverDebug` succeeded. The cutover build warns that it used the machine-local debug signing key, so it may not upgrade an RN Dev install.

Inspected regenerated Light and Dark in-shell images in `apps/mobile-android/app/build/outputs/a2-library/`: memory, bot-notes, folder, reader, files, filter, denied, files-pair, remote-selected, artifacts and artifact-viewer. The PR evidence upload is the lead's responsibility.

NOT RUN: emulator or device verification (this lane's brief prohibits emulators on this machine); evidence upload.
