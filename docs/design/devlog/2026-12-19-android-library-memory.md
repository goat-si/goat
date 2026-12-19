# Android Library Memory

Base `516c6b5246`. Port the Library Memory segment from `apps/mobile/src/features/library/HostMemoryBrowser.tsx`, `hostMemoryClient.ts`, `hostMemoryReader.ts`, and `features/goat-bot/MobileBotMemory.tsx`. `core/GoatMemoryClient.kt` supplies machine-scoped status, list, read, and bot notes; preview provides sample data, while an unbound session has no seam. `ui/features/library/` owns navigation, search, retries, and capability gating.

Audit: a missing list method yields the unavailable card, while an offline machine shows the connection card; a known disabled capability must not call memory. Back first closes the reader, then returns from a folder, with Library search taking priority. Pending reads are cancelled on close; reconnect reads the file again only after a fresh list authorizes it.

Verification: `:app:testPreviewDebugUnitTest --tests si.goat.mobile.ui.features.library.MemoryRulesTest` initially failed on missing symbols, then passed. The full locked Gradle invocation `:app:testPreviewDebugUnitTest :app:testPreviewReleaseUnitTest :app:assemblePreviewDebug` exited 0: 260 Debug tests and 257 Release tests, zero failures or skips, plus Debug assembly. The Android 15 Robolectric Memory contact sheet rendered and was visually inspected in Light and Dark: populated, folder, reader, unavailable, and bot notes. An earlier full run saw the existing demo contact walk fail on a thread navigation; it passed alone and on the final full run.

NOT RUN: emulator verification (lane instruction); live host calls (the native app remains unbound); independent review (worker brief forbids subagents).

Follow-up: folder and reader Back controls stay pinned above the scroll body, matching `HostMemoryBrowser.tsx:408-419, 516-536`. The full locked Debug/Release/assembly gate was rerun successfully after this change, and all ten headless images were inspected again.

The final Memory contact-sheet test also mounts the Library screen with a disabled host capability and checks that Browse files selects the Files segment. The full locked gate exited 0 again; Release and assembly were up to date because only the Debug test changed.

The Memory render test now also observes a pending list request and an offline machine without a host call. Its first run hung while settling frames for the animated progress indicator; inspecting the pending state without draining animation frames fixed the harness. The focused test and the complete locked gate then exited 0 (260 Debug tests, 257 Release tests, no failures or skips; Release and assembly up to date).
