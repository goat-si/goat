# Android Library machine selection

Base: `627b50bee6`. The RN selection rule is in `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:150-201`: a Library choice holds until the shared selection revision changes; remote choices do not replace the last browsable machine. Added a pure Kotlin implementation and focused tests as a foundation for the Library port. The rule is not yet connected to the screen, persistence, or the shared fleet store.

Verification: `:app:testPreviewDebugUnitTest --tests si.goat.mobile.ui.features.library.LibrarySelectionRulesTest` failed first on the missing class and passed after implementation (2 tests, 0 failures). Gradle ran with the shared lock and Java 17.

Charter deviation: rules are Kotlin because this trunk has no generated Rust bindings; the lane lead approved this temporary boundary.

NOT RUN: full Library port, debug/release suites, assemble, discipline check, headless captures, emulator. This entry does not claim Library parity or readiness.

Follow-up: added `LibraryModels.kt`, `LibraryRules.kt`, and `LibraryRulesTest.kt`. The red-first Kotlin compile failed on the missing rule types; after implementation a direct Kotlin/JUnit run passed 3 tests, 0 failures. These tests cover default segment, filter copy and clear-on-close, name/path matching, and empty-state choice. The screen rewrite is unfinished and unverified.

BLOCKED: the machine-wide Gradle lock was already held; the queued debug test and assemble did not start. The visible Java processes were daemons, but ownership of the lock was not established, and this task did not remove it. `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` returned 0 findings for the committed range only. NOT RUN: Gradle debug suite and assemble, release suite, UI evidence and emulator. The uncommitted screen rewrite needs compilation, regression checks, machine picker and project navigation integration before it can be accepted.

Follow-up: removed the invented Library cards and routes, added the RN segment and search controls, project filtering and pair state, and exposed machine-picker and project-files callbacks. RN reference: `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:132-201,232-248,325-448,547-627`. Memory and Artifacts bodies remain deliberately empty for the next slice. `FilesBrowserScreen` accepts a thread id but not the environment, project, or root required by RN, so the shell does not connect the project callback. The shared fleet picker likewise remains for integration with the Bots lane. Settings content belongs to a separate lane.

Verification in progress: the first full Debug run compiled and assembled but had 1 failure in 253 tests because its contact-sheet walk used the deleted Library PR card. That walk now takes the thread PR entry; a focused contact-sheet run passed it. The Library-specific Robolectric capture test passed after clearing Robolectric's initial focus and produced Light/Dark captures of Memory, populated Files, Files filter, and the no-machine pair card. Inspected all eight. `NOT RUN:` full suites on the final changes, discipline on the final commit, emulator, Memory and Artifacts bodies or their captures.
