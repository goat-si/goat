# Android Library A05 post-merge check

Base `55986e21ad` merges Android trunk `e04c94bd3f`. Compared with RN `262794c8b540`: the Files/Memory/Artifacts segments, machine precedence, saved browsable choice and remote-only state follow `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:132-201,383-448,510-566`. The path and chip use the same selected label. Project entry is gated on the registered `ProjectFiles` route, absent in this tree. A12's registered ArtifactViewer receives row and actions routes; the browser uses A12's existing package. Memory has list, folder, reader, back and retry; bot shares prune files older than 24 hours. No fleet-store construction lines were changed.

Plan and focused audit: keep the existing UI and client interfaces; examine selection and the asynchronous memory list/read boundary for stale navigation; test the resulting behavior and the four requested regressions. No shared-client edits are in scope.

A memory refresh used to reopen the file captured at refresh start even after the reader changed. `MemoryController` now records reader revisions and only resumes the same selection; it drops the old document while refreshing. The new `MemoryControllerTest.refreshingDoesNotReplaceAFileOpenedWhileTheListIsLoading` failed on the original code (3 tests, 1 failure), then passed in the requested gate. The fleet integration test is pinned to SDK 34 after the merged target SDK 36 made Robolectric's maximum SDK 35 reject its initialization.

Verification: from `apps/mobile-android`, `with-gradle-lock.sh b1-a05 :app:testPreviewDebugUnitTest --tests '*LibraryFleetIntegrationTest' --tests '*LibrarySelectionRulesTest' --tests '*MemoryControllerTest' --tests '*BotLibraryShareTest'` exited 0: seven tests, zero failures/errors/skips. Other lane fleet changes were present in the shared worktree during this run, so it does not independently prove the committed tree. `git diff --check` passed.

Live gaps: `LiveGoatCoreClient` does not implement `GoatLibraryClient`, `GoatMemoryClient`, `GoatBotLibraryClient`, or `GoatRemoteMachinesSource`. RN project and capability reads are `LibraryTabScreen.tsx:125,153,204-220`; memory capability/status/list/read are `features/library/hostMemoryClient.ts:147-160,201-216`; bot notes/files are `features/goat-bot/MobileBotMemory.tsx:86` and `features/goat-bot/MobileBotLibrary.tsx:56`. Artifact host calls default to `notAttached` in `core/GoatRichContentHost.kt:19-28`; RN calls are `features/artifacts/artifactsClient.ts:68-103`. These require shared live-client work outside the lane. N15-302's empty live/cutover initial sections remain in `core/LiveGoatCoreClient.kt:54` and `core/CutoverGatedGoatCoreClient.kt:97`; N15-301 could not be identified from repository references.

QA scenarios for the integrator: switch all three segments; switch a paired machine then a remote machine and return to All; confirm path and chip agree and saved browsable selection survives; filter projects and verify route availability; open an artifact and its actions, back and refresh; navigate memory folder/file/back, retry failed reads and revalidate on reconnect; share a bot file and confirm expired cached shares are pruned. Live scenarios depend on the bindings above.

NOT RUN: emulator, contact sheets, full Gradle, CI and PR checks, per lane scope. Live host QA and N15-301 acceptance criteria remain unverified.

## B1 fleet integration and N15-301

N15-301 requires All machines to respect the last browsable choice, followed by RN's online,
rank and recent activity order. The original regression passed for a saved machine. A second case
failed by choosing the offline office machine over a connecting studio machine. The Library now
uses the same fleet provider as the other tabs and RN's grouping of connecting and online hosts.
A local pick updates recent machines without changing the shared selection. The machine label
feeds both the path and the chip. See RN `262794c8b540`,
`apps/mobile/src/features/workspace/LibraryTabScreen.tsx:153-202` and
`apps/mobile/src/features/fleet/fleetModel.ts:101-123,792-803`.

On the updated sources following `717ea20d38`, focused `:app:testPreviewDebugUnitTest` ran 24 tests
with zero errors, failures or skips across the four fleet suites, WorkspaceFleetScope, LibraryRules,
LibrarySelectionRules, LibraryFleetIntegration, MemoryController and BotLibraryShare.
The A12 browser opens its registered viewer. N15-302 needs no extra adapter change on this base.
No edits to the pull request fixtures.
NOT RUN: device, live host, contact sheets, full Gradle and CI under centralized QA.
