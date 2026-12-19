# Android Library selection and share retention

Merged `origin/goat2_native_android_trunk` at `52f957cf26597bea346e2e9304fe62de9785518a` in `00cb10f1d5`: retain trunk's live preview pull-request hosts and rich-content delegates, plus the Library/fleet hooks. The debug demo no longer remaps old environment IDs. A focused headless sheet regression covers PRs #6541 and #6550 on the demo thread's `host-mac-lan`.

RN `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:150-182` keeps the saved Library machine when the shared choice is All machines, then uses the fleet's online, activity and label order. The contact-sheet red run failed both `allMachinesUsesSavedLibraryChoice` and `allMachinesFallsBackToOnlineMachineBeforeOfflineActiveHost` before `0c08427b5c`.

RN `apps/mobile/src/lib/attachmentDownload.ts:17,84-105` keeps shares for 24 hours and prunes old cache entries on the next share. `BotLibraryRetentionTest.sharingRemovesExpiredFilesButKeepsRecentAndNewFile` failed on its old-file assertion before `cce7ebd136`; the retained test now also exercises the cutoff and provider read grant with an injected clock. An earlier red attempt failed before the assertion because of Robolectric's static FileProvider cache; the isolated run provided the behavior failure.

NOT RUN: final seven-task Android gate, PR route regression, final discipline check, headless capture inspection and push; pending the shared Gradle queue.
