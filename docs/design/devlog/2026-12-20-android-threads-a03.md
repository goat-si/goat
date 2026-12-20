# Android Threads A03: row and binding audit

Base: `e56d44528e`; React Native reference: `262794c8b540`.

Plan: audit the wired Threads list and its action, navigation, localization and index seams; fix row-level safety and cover it with the focused partition, localization and action tests. The lane does not own the shared live client, shell, fleet, or PR fixtures.

Reference: `apps/mobile/src/features/threads/threadListV2.ts:130-153` resolves triage, `thread-list-v2-items.tsx:888-967,1097-1111,1195-1238,1311-1366,1432-1485` renders the swipe, badges, slim metadata and long-press menu, and `thread-row-menu.tsx:6-7` applies the Android menu variant. `use-open-thread-pull-requests.ts:17-28` scopes a PR list to the thread and `usePagedThreadList.ts:203-238` advances the index pager. Undo is planned in `features/home/useThreadListActions.ts:427-439,468-493`.

Changes: a single PR badge requires real project and repository identifiers, and its destination must be drawable for the actual route. Undo is offered only when every step in its restoration plan has an available call. Focused regression cases cover both and exercise the nine row-localization resource sets.

Remaining bindings: `LiveGoatCoreClient` and `CutoverGatedGoatCoreClient` do not implement `ThreadsListClient` or `ThreadsListActionsClient`; only preview does. Thus live row mutations, richer metadata, scoped index-page loading and Woke acknowledgement still need real host/client bindings. Live `loadMoreThreads` only repaints the cache. These cannot be completed in this slice without changing shared clients. Row menu and undo text outside the existing localized status/PR labels also need localization.

QA scenarios for integration: left swipe settle/snooze/wake and undo on a real paired host; long-press available and denied actions; stacked PR opens the originating environment/thread; single PR opens the correct repository; switch machine/project while paging; verify slim metadata and no ordinary message preview; exercise queued, Woke, pin, status and PR accessibility in all nine locales.

Verification: `scripts/disk-preflight.sh` passed (262 GB free). The authorized `with-gradle-lock.sh b1-a03 :app:testPreviewDebugUnitTest --tests '*ThreadsRowLocalizationTest' --tests '*ThreadsListV2PartitionTest' --tests '*ThreadsRowActions*Test'` compiled production Kotlin, but `compilePreviewDebugUnitTestKotlin` failed before tests ran: `WorkspaceFleetScopeTest.kt` cannot resolve `WorkspaceFleetSelection`, `BotsTabStateTest.kt` has no `fleet` parameter, and `ComponentGalleryContent.kt` has an ambiguous `GoatLoadingSkeleton` overload. These sources are outside this lane's ownership. `git diff --check` passed.

NOT RUN: focused tests (test compilation blocked as above), emulator, visual captures, full Gradle, CI and PR gates (outside delegated scope). Red-first run was not obtained because the focused command waited on the shared Gradle lock while the implementation proceeded.

## B1 integration proof

The prior 33 interrupted paths from `a720092e89` are preserved in `f3d7fc443e`.
Merge `e56d44528e` adds Android base `e04c94bd3f`. After the scoped changes in
`fda95fe3bc`, the shell now provides one fleet before creating the Threads model and
passes that instance to Bots as well. The previous missing constructor and scope errors
were resolved. The list skeleton has a distinct name from the gallery's card skeleton.
The affected Robolectric suites select the supported Android SDK 35.

- N18-303 uses `ThreadsComponents.kt:108-153` for left swipe and long press, and
  `ThreadsScreen.kt:367-396,444-452` for dispatch and undo. Right swipes have no action.
- N18-306 uses `ThreadsComponents.kt:384` and `ThreadsRowMetaComponents.kt:121-178`
  for slim metadata and `threads_row_strings.xml` for the nine row locales.
- RN `262794c8b540` registers search in `ThreadsTabHeader.tsx:67` and jump targets in
  `HomeScreen.tsx:556` and `threadKeyboardShortcuts.ts:17-43`. Ctrl+Shift+H is a draft
  command in `NewTaskDraftScreen.tsx:378-379`. The list registers search and jumps
  with the adaptive keyboard registry while visible. The shell owns that registry.
- The keyboard regression failed on the missing search handler, then passed with the
  real list, a machine selection change, scoped navigation and disposal.
  Focused `:app:testPreviewDebugUnitTest` ran 49 tests across 11 suites with no
  failures, errors or skips. This supersedes the incomplete compile cited above.
- NOT RUN: emulator, live host, full Gradle, gallery, contact sheets, CI or landing.
