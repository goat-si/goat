# Android Library machine selection

Base: `627b50bee6`. The RN selection rule is in `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:150-201`: a Library choice holds until the shared selection revision changes; remote choices do not replace the last browsable machine. Added a pure Kotlin implementation and focused tests as a foundation for the Library port. The rule is not yet connected to the screen, persistence, or the shared fleet store.

Verification: `:app:testPreviewDebugUnitTest --tests si.goat.mobile.ui.features.library.LibrarySelectionRulesTest` failed first on the missing class and passed after implementation (2 tests, 0 failures). Gradle ran with the shared lock and Java 17.

Charter deviation: rules are Kotlin because this trunk has no generated Rust bindings; the lane lead approved this temporary boundary.

NOT RUN: full Library port, debug/release suites, assemble, discipline check, headless captures, emulator. This entry does not claim Library parity or readiness.
